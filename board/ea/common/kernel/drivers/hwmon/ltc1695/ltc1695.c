// SPDX-License-Identifier: GPL-2.0
/*
 * Linear Technology LTC1695 SMBus fan speed controller (i2c-0 @ 0x74 on the
 * Control4 EA-5 v1).
 *
 * Protocol (LTC1695 datasheet):
 *   SMBus Send Byte:    bits [5:0] = 6-bit DAC (0 = shutdown, 63 = full Vcc)
 *                       bit  [6]   = BOOST (250 ms full-Vcc start-up pulse)
 *   SMBus Receive Byte: bit  [0]   = OC (overcurrent), bit [1] = THE (overtemp)
 *
 * Exposes hwmon "ltc1695" (pwm1 0..255, pwm1_enable, fan1_fault) and thermal
 * cooling device "ltc1695-fan" using standard DT `cooling-levels`, matching
 * pwm-fan's fail-safe contract (starts at max speed until the thermal zone
 * binds and steps it down) and sysmond's fan interface.
 */

#include <linux/bits.h>
#include <linux/device.h>
#include <linux/err.h>
#include <linux/hwmon.h>
#include <linux/i2c.h>
#include <linux/lockdep.h>
#include <linux/math.h>
#include <linux/minmax.h>
#include <linux/module.h>
#include <linux/mutex.h>
#include <linux/of.h>
#include <linux/property.h>
#include <linux/thermal.h>
#include <linux/types.h>

#define LTC1695_DAC_MAX		63
#define LTC1695_BOOST		BIT(6)
#define LTC1695_PWM_MAX		255
#define LTC1695_STAT_OC		BIT(0)
#define LTC1695_STAT_THE	BIT(1)
#define LTC1695_STAT_FAULT	(LTC1695_STAT_OC | LTC1695_STAT_THE)

struct ltc1695_data {
	struct i2c_client *client;
	struct mutex lock;	/* guards I2C writes and pwm/dac/state/faulted */
	unsigned int pwm;
	u8 dac;
	bool faulted;
	unsigned int state;
	unsigned int max_state;
	unsigned int *cooling_levels;
};

static int ltc1695_set_pwm_locked(struct ltc1695_data *data, unsigned int pwm)
{
	u8 dac, cmd;
	int ret;

	lockdep_assert_held(&data->lock);
	if (pwm > LTC1695_PWM_MAX)
		return -EINVAL;

	dac = pwm ? max_t(u8, 1, DIV_ROUND_CLOSEST(pwm * LTC1695_DAC_MAX,
						   LTC1695_PWM_MAX)) : 0;
	/* Issue a 250 ms full-Vcc boost pulse when starting from stop or fault. */
	cmd = (dac && (!data->dac || data->faulted)) ? (dac | LTC1695_BOOST) : dac;
	ret = i2c_smbus_write_byte(data->client, cmd);
	if (!ret) {
		data->pwm = pwm;
		data->dac = dac;
		data->faulted = false;
	}
	return ret;
}

static void ltc1695_update_state_locked(struct ltc1695_data *data,
					unsigned int pwm)
{
	unsigned int i;

	lockdep_assert_held(&data->lock);
	if (!data->cooling_levels)
		return;
	for (i = 0; i < data->max_state; i++) {
		if (pwm < data->cooling_levels[i + 1])
			break;
	}
	data->state = i;
}

static umode_t ltc1695_is_visible(const void *drvdata,
				  enum hwmon_sensor_types type,
				  u32 attr, int channel)
{
	if (type == hwmon_pwm && attr == hwmon_pwm_input)
		return 0644;
	if (type == hwmon_pwm && attr == hwmon_pwm_enable)
		return 0444;
	if (type == hwmon_fan && attr == hwmon_fan_fault)
		return 0444;
	return 0;
}

static int ltc1695_read(struct device *dev, enum hwmon_sensor_types type,
			u32 attr, int channel, long *val)
{
	struct ltc1695_data *data = dev_get_drvdata(dev);
	int st;

	if (type == hwmon_fan && attr == hwmon_fan_fault) {
		mutex_lock(&data->lock);
		st = i2c_smbus_read_byte(data->client);
		if (st >= 0) {
			bool fault = !!(st & LTC1695_STAT_FAULT);

			if (fault)
				data->faulted = true;
			*val = fault;
			st = 0;
		}
		mutex_unlock(&data->lock);
		return st;
	}

	if (type != hwmon_pwm)
		return -EOPNOTSUPP;

	mutex_lock(&data->lock);
	switch (attr) {
	case hwmon_pwm_input:
		*val = data->pwm;
		st = 0;
		break;
	case hwmon_pwm_enable:
		*val = data->cooling_levels ? 2 : 1;
		st = 0;
		break;
	default:
		st = -EOPNOTSUPP;
		break;
	}
	mutex_unlock(&data->lock);
	return st;
}

static int ltc1695_write(struct device *dev, enum hwmon_sensor_types type,
			 u32 attr, int channel, long val)
{
	struct ltc1695_data *data = dev_get_drvdata(dev);
	int ret;

	if (type != hwmon_pwm || attr != hwmon_pwm_input)
		return -EOPNOTSUPP;
	if (val < 0 || val > LTC1695_PWM_MAX)
		return -EINVAL;

	mutex_lock(&data->lock);
	ret = ltc1695_set_pwm_locked(data, val);
	if (!ret)
		ltc1695_update_state_locked(data, val);
	mutex_unlock(&data->lock);
	return ret;
}

static const struct hwmon_ops ltc1695_hwmon_ops = {
	.is_visible = ltc1695_is_visible,
	.read = ltc1695_read,
	.write = ltc1695_write,
};

static const struct hwmon_channel_info * const ltc1695_info[] = {
	HWMON_CHANNEL_INFO(pwm, HWMON_PWM_INPUT | HWMON_PWM_ENABLE),
	HWMON_CHANNEL_INFO(fan, HWMON_F_FAULT),
	NULL
};

static const struct hwmon_chip_info ltc1695_chip_info = {
	.ops = &ltc1695_hwmon_ops,
	.info = ltc1695_info,
};

static int ltc1695_get_max_state(struct thermal_cooling_device *cdev,
				 unsigned long *state)
{
	struct ltc1695_data *data = cdev->devdata;

	*state = data->max_state;
	return 0;
}

static int ltc1695_get_cur_state(struct thermal_cooling_device *cdev,
				 unsigned long *state)
{
	struct ltc1695_data *data = cdev->devdata;

	mutex_lock(&data->lock);
	*state = data->state;
	mutex_unlock(&data->lock);
	return 0;
}

static int ltc1695_set_cur_state(struct thermal_cooling_device *cdev,
				 unsigned long state)
{
	struct ltc1695_data *data = cdev->devdata;
	unsigned int target;
	int ret = 0;

	if (state > data->max_state)
		return -EINVAL;

	target = data->cooling_levels[state];
	mutex_lock(&data->lock);
	if (data->state != state || data->pwm != target) {
		ret = ltc1695_set_pwm_locked(data, target);
		if (!ret)
			data->state = state;
	}
	mutex_unlock(&data->lock);
	return ret;
}

static const struct thermal_cooling_device_ops ltc1695_cooling_ops = {
	.get_max_state = ltc1695_get_max_state,
	.get_cur_state = ltc1695_get_cur_state,
	.set_cur_state = ltc1695_set_cur_state,
};

static int ltc1695_parse_cooling(struct device *dev, struct ltc1695_data *data)
{
	int count, i, ret;

	if (!device_property_present(dev, "cooling-levels"))
		return 0;

	count = device_property_count_u32(dev, "cooling-levels");
	if (count <= 0)
		return count ? count : -EINVAL;

	data->cooling_levels = devm_kcalloc(dev, count,
					    sizeof(*data->cooling_levels),
					    GFP_KERNEL);
	if (!data->cooling_levels)
		return -ENOMEM;

	ret = device_property_read_u32_array(dev, "cooling-levels",
					     data->cooling_levels, count);
	if (ret)
		return ret;

	for (i = 0; i < count; i++) {
		if (data->cooling_levels[i] > LTC1695_PWM_MAX)
			return -EINVAL;
		if (i > 0 && data->cooling_levels[i] < data->cooling_levels[i - 1])
			return -EINVAL;
	}
	data->max_state = count - 1;
	return 0;
}

static void ltc1695_stop(void *ptr)
{
	struct ltc1695_data *data = ptr;

	mutex_lock(&data->lock);
	ltc1695_set_pwm_locked(data, 0);
	mutex_unlock(&data->lock);
}

static int ltc1695_probe(struct i2c_client *client)
{
	struct device *dev = &client->dev;
	struct ltc1695_data *data;
	struct device *hwmon;
	unsigned int initial_pwm;
	int ret;

	if (!i2c_check_functionality(client->adapter, I2C_FUNC_SMBUS_BYTE))
		return -EOPNOTSUPP;

	/* Confirm the chip answers before registering hwmon/cooling devices. */
	ret = i2c_smbus_read_byte(client);
	if (ret < 0)
		return ret;

	data = devm_kzalloc(dev, sizeof(*data), GFP_KERNEL);
	if (!data)
		return -ENOMEM;

	data->client = client;
	data->faulted = !!(ret & LTC1695_STAT_FAULT);
	ret = devm_mutex_init(dev, &data->lock);
	if (ret)
		return ret;
	i2c_set_clientdata(client, data);

	ret = ltc1695_parse_cooling(dev, data);
	if (ret)
		return ret;

	/*
	 * Fail-safe: hold the fan at its top cooling level until the thermal
	 * zone binds and steps it down (matching pwm-fan; a failed sensor
	 * leaves the board cooled rather than silently uncooled).
	 */
	initial_pwm = data->cooling_levels ? data->cooling_levels[data->max_state]
					   : LTC1695_PWM_MAX;
	mutex_lock(&data->lock);
	ret = ltc1695_set_pwm_locked(data, initial_pwm);
	data->state = data->max_state;
	mutex_unlock(&data->lock);
	if (ret)
		return ret;

	ret = devm_add_action_or_reset(dev, ltc1695_stop, data);
	if (ret)
		return ret;

	hwmon = devm_hwmon_device_register_with_info(dev, "ltc1695", data,
						     &ltc1695_chip_info, NULL);
	if (IS_ERR(hwmon))
		return PTR_ERR(hwmon);

	if (IS_ENABLED(CONFIG_THERMAL) && data->cooling_levels) {
		struct thermal_cooling_device *cdev;

		cdev = devm_thermal_of_child_cooling_device_register(
			dev, dev->of_node, "ltc1695-fan", data,
			&ltc1695_cooling_ops);
		if (IS_ERR(cdev))
			return PTR_ERR(cdev);
	}

	return 0;
}

static void ltc1695_shutdown(struct i2c_client *client)
{
	struct ltc1695_data *data = i2c_get_clientdata(client);

	if (data)
		ltc1695_stop(data);
}

static const struct of_device_id ltc1695_of_match[] = {
	{ .compatible = "lltc,ltc1695" },
	{ }
};
MODULE_DEVICE_TABLE(of, ltc1695_of_match);

static const struct i2c_device_id ltc1695_id[] = {
	{ "ltc1695" },
	{ }
};
MODULE_DEVICE_TABLE(i2c, ltc1695_id);

static struct i2c_driver ltc1695_driver = {
	.driver = {
		.name = "ltc1695",
		.of_match_table = ltc1695_of_match,
	},
	.probe = ltc1695_probe,
	.shutdown = ltc1695_shutdown,
	.id_table = ltc1695_id,
};
module_i2c_driver(ltc1695_driver);

MODULE_DESCRIPTION("Linear Technology LTC1695 SMBus fan speed controller");
MODULE_LICENSE("GPL");
