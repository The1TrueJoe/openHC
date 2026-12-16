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
 * Exposes hwmon "ltc1695" (pwm1 0..255) and thermal cooling device
 * "ltc1695-fan" using standard DT `cooling-levels`, matching pwm-fan and
 * sysmond's fan contract.
 */

#include <linux/bits.h>
#include <linux/device.h>
#include <linux/err.h>
#include <linux/hwmon.h>
#include <linux/i2c.h>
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

struct ltc1695_data {
	struct i2c_client *client;
	struct mutex lock;
	unsigned int pwm;
	u8 dac;
	unsigned int state;
	unsigned int max_state;
	unsigned int *cooling_levels;
};

static int ltc1695_set_pwm(struct ltc1695_data *data, unsigned int pwm)
{
	u8 dac, cmd;
	int ret;

	if (pwm > LTC1695_PWM_MAX)
		return -EINVAL;

	dac = pwm ? max_t(u8, 1, DIV_ROUND_CLOSEST(pwm * LTC1695_DAC_MAX,
						   LTC1695_PWM_MAX)) : 0;

	mutex_lock(&data->lock);
	/* Issue a 250 ms start-up boost pulse when starting from a stop. */
	cmd = (dac && !data->dac) ? (dac | LTC1695_BOOST) : dac;
	ret = i2c_smbus_write_byte(data->client, cmd);
	if (!ret) {
		data->pwm = pwm;
		data->dac = dac;
	}
	mutex_unlock(&data->lock);

	return ret;
}

static void ltc1695_update_state(struct ltc1695_data *data, unsigned int pwm)
{
	unsigned int i;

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
	return 0;
}

static int ltc1695_read(struct device *dev, enum hwmon_sensor_types type,
			u32 attr, int channel, long *val)
{
	struct ltc1695_data *data = dev_get_drvdata(dev);

	if (type != hwmon_pwm)
		return -EOPNOTSUPP;

	switch (attr) {
	case hwmon_pwm_input:
		*val = data->pwm;
		return 0;
	case hwmon_pwm_enable:
		*val = 1;
		return 0;
	default:
		return -EOPNOTSUPP;
	}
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

	ret = ltc1695_set_pwm(data, val);
	if (!ret)
		ltc1695_update_state(data, val);
	return ret;
}

static const struct hwmon_ops ltc1695_hwmon_ops = {
	.is_visible = ltc1695_is_visible,
	.read = ltc1695_read,
	.write = ltc1695_write,
};

static const struct hwmon_channel_info * const ltc1695_info[] = {
	HWMON_CHANNEL_INFO(pwm, HWMON_PWM_INPUT | HWMON_PWM_ENABLE),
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

	*state = data->state;
	return 0;
}

static int ltc1695_set_cur_state(struct thermal_cooling_device *cdev,
				 unsigned long state)
{
	struct ltc1695_data *data = cdev->devdata;
	int ret;

	if (state > data->max_state)
		return -EINVAL;
	if (state == data->state)
		return 0;

	ret = ltc1695_set_pwm(data, data->cooling_levels[state]);
	if (!ret)
		data->state = state;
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

	count = device_property_count_u32(dev, "cooling-levels");
	if (count <= 0)
		return 0;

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
	}
	data->max_state = count - 1;
	return 0;
}

static int ltc1695_probe(struct i2c_client *client)
{
	struct device *dev = &client->dev;
	struct ltc1695_data *data;
	struct device *hwmon;
	int ret;

	if (!i2c_check_functionality(client->adapter,
				     I2C_FUNC_SMBUS_BYTE))
		return -EOPNOTSUPP;

	/* Confirm the chip answers before registering hwmon/cooling devices. */
	ret = i2c_smbus_read_byte(client);
	if (ret < 0)
		return ret;

	data = devm_kzalloc(dev, sizeof(*data), GFP_KERNEL);
	if (!data)
		return -ENOMEM;

	data->client = client;
	mutex_init(&data->lock);
	i2c_set_clientdata(client, data);

	ret = ltc1695_parse_cooling(dev, data);
	if (ret)
		return ret;

	/* Start off; the thermal zone governor ramps up above the first trip. */
	ret = ltc1695_set_pwm(data, 0);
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
		ltc1695_set_pwm(data, 0);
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
