/*
 * openHC — the HC-800's IO microcontroller, described to the kernel.
 *
 * The LM3S1162 hangs off the 16550A at 0x2E8 (ttyS3). The BIOS describes that
 * UART (a PNP0501 under the LPC bridge) and nothing behind it, so this table
 * adds the missing child. serdev finds it by its UartSerialBusV2 resource, and
 * gpio-ohc-iomcu binds it at boot exactly as it binds the EA's device tree
 * node: _HID PRP0001 plus a "compatible" in _DSD make the driver's OF match
 * table and fwnode reads work unchanged, and the hierarchical data nodes below
 * are the binding's child nodes (control4,io-mcu.yaml).
 *
 * ACPI, not the board device tree, on purpose: on an x86 box whose interrupts
 * belong to ACPI a device-tree UART has no IRQ and is timer-polled, and a
 * polled 16550A at 115200 overruns its 16-byte FIFO on every IR capture. Here
 * the UART stays the BIOS's, IRQ and all, and only the child is ours.
 *
 * Loaded as an ACPI table upgrade: post-image.sh prepends it to the initrd as
 * kernel/firmware/acpi/ssdt-iomcu.aml (CONFIG_ACPI_TABLE_UPGRADE). Nothing on
 * the box's firmware or disk changes.
 */
/*
 * The path is the BIOS's own, read off a live unit
 * (/sys/bus/pnp/devices/00:03/firmware_node/path): all five UARTs are PNP0501
 * under \_SB.PCI0.SBRG, and UAR4 is the one at 0x2E8 on IRQ 10.
 */
DefinitionBlock ("", "SSDT", 2, "OPENHC", "IOMCU", 0x00000001)
{
    External (\_SB.PCI0.SBRG.UAR4, DeviceObj)
    External (\GPBS, IntObj)

    Scope (\_SB.PCI0.SBRG.UAR4)
    {
        Device (IOMC)
        {
            Name (_HID, "PRP0001")
            Name (_DDN, "Control4 IO microcontroller (LM3S1162)")
            Name (_CRS, ResourceTemplate ()
            {
                UartSerialBusV2 (115200, DataBitsEight, StopBitsOne,
                    0x00, LittleEndian, ParityTypeNone, FlowControlNone,
                    0x0010, 0x0010, "\\_SB.PCI0.SBRG.UAR4",
                    0x00, ResourceConsumer, , Exclusive, )
            })
            /*
             * The part's reset is ICH GPIO 33, active low, which the BIOS
             * leaves an output driven high. A _DSD reset-gpios can't name it:
             * gpio_ich has no ACPI node here (its node is in the board device
             * tree), so the driver calls device_reset() and this pulses the
             * line. GP_LVL2 is GPIOBASE (\GPBS, the DSDT's) + 0x38, bit 1.
             * The region lives only while the method runs, so lpc_ich sees no
             * ACPI claim on the bank at boot and keeps its other lines.
             */
            Method (_RST, 0, Serialized)
            {
                OperationRegion (GPL2, SystemIO, \GPBS + 0x38, 0x04)
                Field (GPL2, DWordAcc, NoLock, Preserve)
                {
                        ,   1,
                    IORS,   1
                }
                IORS = Zero
                Sleep (20)
                IORS = One
            }
            /*
             * Settled on a live unit (docs: hc800, IO): 115200; six rear IR
             * jacks plus the front blaster on IROUT_SEND bit 6; the front
             * receiver; four relays (a 0-based index on the wire) and four
             * contacts; no MCU-routed serial (the rear RS-232 ports are host
             * UARTs). Pins from docs shared/io-mcu-pinmap (stock LM3S1162
             * block 2), as <port pin> with port A..H = 0..7: two PWM carriers
             * gated onto each jack by two active-low lines, a third line per
             * jack held low.
             */
            Name (_DSD, Package ()
            {
                ToUUID ("daffd814-6eba-4d8c-8a91-bc9bbf4aa301"),
                Package ()
                {
                    Package () { "compatible", Package () {
                        "control4,lm3s1162-io-mcu", "control4,io-mcu" } },
                    Package () { "current-speed", 115200 },
                    /* openHC's image, written at boot when the part runs another;
                     * restore puts Control4's back. */
                    Package () { "firmware-name", "openhc/io-mcu-lm3s1162.bin" },
                    Package () { "control4,ir-carriers", Package () { 3, 1, 5, 3 } },
                    Package () { "control4,ir-gates-active-low", 1 },
                    Package () { "control4,hold-low-pins", Package () {
                        5, 4, 5, 5, 0, 7, 0, 6, 3, 6, 3, 7 } },
                    Package () { "control4,heartbeat-pin", Package () { 5, 1 } },
                },
                ToUUID ("dbb8e3e6-5886-4ba6-8795-1319f52a966b"),
                Package ()
                {
                    Package () { "jack@1", "JK01" },
                    Package () { "jack@2", "JK02" },
                    Package () { "jack@3", "JK03" },
                    Package () { "jack@4", "JK04" },
                    Package () { "jack@5", "JK05" },
                    Package () { "jack@6", "JK06" },
                    Package () { "ir-blaster", "IRBL" },
                    Package () { "ir-receiver", "IRRX" },
                    Package () { "relays", "RLYS" },
                    Package () { "contacts", "CONS" },
                }
            })
            Name (JK01, Package ()
            {
                ToUUID ("daffd814-6eba-4d8c-8a91-bc9bbf4aa301"),
                Package ()
                {
                    Package () { "reg", 1 },
                    Package () { "label", "IR 1" },
                    Package () { "control4,ir-channel", 0 },
                    Package () { "control4,ir-gates", Package () { 2, 7, 0, 2, 6, 1 } },
                }
            })
            Name (JK02, Package ()
            {
                ToUUID ("daffd814-6eba-4d8c-8a91-bc9bbf4aa301"),
                Package ()
                {
                    Package () { "reg", 2 },
                    Package () { "label", "IR 2" },
                    Package () { "control4,ir-channel", 1 },
                    Package () { "control4,ir-gates", Package () { 2, 5, 0, 2, 4, 1 } },
                }
            })
            Name (JK03, Package ()
            {
                ToUUID ("daffd814-6eba-4d8c-8a91-bc9bbf4aa301"),
                Package ()
                {
                    Package () { "reg", 3 },
                    Package () { "label", "IR 3" },
                    Package () { "control4,ir-channel", 2 },
                    Package () { "control4,ir-gates", Package () { 1, 4, 0, 1, 5, 1 } },
                }
            })
            Name (JK04, Package ()
            {
                ToUUID ("daffd814-6eba-4d8c-8a91-bc9bbf4aa301"),
                Package ()
                {
                    Package () { "reg", 4 },
                    Package () { "label", "IR 4" },
                    Package () { "control4,ir-channel", 3 },
                    Package () { "control4,ir-gates", Package () { 1, 6, 0, 5, 2, 1 } },
                }
            })
            Name (JK05, Package ()
            {
                ToUUID ("daffd814-6eba-4d8c-8a91-bc9bbf4aa301"),
                Package ()
                {
                    Package () { "reg", 5 },
                    Package () { "label", "IR 5" },
                    Package () { "control4,ir-channel", 4 },
                    Package () { "control4,ir-gates", Package () { 4, 0, 0, 4, 1, 1 } },
                }
            })
            Name (JK06, Package ()
            {
                ToUUID ("daffd814-6eba-4d8c-8a91-bc9bbf4aa301"),
                Package ()
                {
                    Package () { "reg", 6 },
                    Package () { "label", "IR 6" },
                    Package () { "control4,ir-channel", 5 },
                    Package () { "control4,ir-gates", Package () { 4, 2, 0, 4, 3, 1 } },
                }
            })
            Name (IRBL, Package ()
            {
                ToUUID ("daffd814-6eba-4d8c-8a91-bc9bbf4aa301"),
                Package ()
                {
                    Package () { "control4,ir-channel", 6 },
                    Package () { "control4,ir-gates", Package () { 5, 0, 0, 3, 5, 1 } },
                }
            })
            Name (IRRX, Package ()
            {
                ToUUID ("daffd814-6eba-4d8c-8a91-bc9bbf4aa301"),
                Package () { Package () { "control4,ir-pin", Package () { 3, 4 } } }
            })
            Name (RLYS, Package ()
            {
                ToUUID ("dbb8e3e6-5886-4ba6-8795-1319f52a966b"),
                Package ()
                {
                    Package () { "relay@0", "RLY0" },
                    Package () { "relay@1", "RLY1" },
                    Package () { "relay@2", "RLY2" },
                    Package () { "relay@3", "RLY3" },
                }
            })
            Name (RLY0, Package ()
            {
                ToUUID ("daffd814-6eba-4d8c-8a91-bc9bbf4aa301"),
                Package ()
                {
                    Package () { "reg", 0 },
                    Package () { "label", "Relay 1" },
                    Package () { "control4,pin", Package () { 0, 5 } },
                }
            })
            Name (RLY1, Package ()
            {
                ToUUID ("daffd814-6eba-4d8c-8a91-bc9bbf4aa301"),
                Package ()
                {
                    Package () { "reg", 1 },
                    Package () { "label", "Relay 2" },
                    Package () { "control4,pin", Package () { 0, 4 } },
                }
            })
            Name (RLY2, Package ()
            {
                ToUUID ("daffd814-6eba-4d8c-8a91-bc9bbf4aa301"),
                Package ()
                {
                    Package () { "reg", 2 },
                    Package () { "label", "Relay 3" },
                    Package () { "control4,pin", Package () { 0, 3 } },
                }
            })
            Name (RLY3, Package ()
            {
                ToUUID ("daffd814-6eba-4d8c-8a91-bc9bbf4aa301"),
                Package ()
                {
                    Package () { "reg", 3 },
                    Package () { "label", "Relay 4" },
                    Package () { "control4,pin", Package () { 0, 2 } },
                }
            })
            Name (CONS, Package ()
            {
                ToUUID ("dbb8e3e6-5886-4ba6-8795-1319f52a966b"),
                Package ()
                {
                    Package () { "contact@0", "CON0" },
                    Package () { "contact@1", "CON1" },
                    Package () { "contact@2", "CON2" },
                    Package () { "contact@3", "CON3" },
                }
            })
            Name (CON0, Package ()
            {
                ToUUID ("daffd814-6eba-4d8c-8a91-bc9bbf4aa301"),
                Package ()
                {
                    Package () { "reg", 0 },
                    Package () { "label", "Contact 1" },
                    Package () { "control4,pin", Package () { 1, 0 } },
                    Package () { "control4,active-low", 1 },
                }
            })
            Name (CON1, Package ()
            {
                ToUUID ("daffd814-6eba-4d8c-8a91-bc9bbf4aa301"),
                Package ()
                {
                    Package () { "reg", 1 },
                    Package () { "label", "Contact 2" },
                    Package () { "control4,pin", Package () { 1, 1 } },
                    Package () { "control4,active-low", 1 },
                }
            })
            Name (CON2, Package ()
            {
                ToUUID ("daffd814-6eba-4d8c-8a91-bc9bbf4aa301"),
                Package ()
                {
                    Package () { "reg", 2 },
                    Package () { "label", "Contact 3" },
                    Package () { "control4,pin", Package () { 1, 2 } },
                    Package () { "control4,active-low", 1 },
                }
            })
            Name (CON3, Package ()
            {
                ToUUID ("daffd814-6eba-4d8c-8a91-bc9bbf4aa301"),
                Package ()
                {
                    Package () { "reg", 3 },
                    Package () { "label", "Contact 4" },
                    Package () { "control4,pin", Package () { 1, 3 } },
                    Package () { "control4,active-low", 1 },
                }
            })
        }
    }
}
