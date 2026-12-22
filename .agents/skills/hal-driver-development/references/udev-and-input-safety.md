# udev Grants and Input Safety

Two failures sit behind these rules. A vendor-wide hidraw grant let every
member of the fallback group read keystrokes. A claimed interface detached
`usbhid`, and the user's mouse stopped.

## What to grant

Every descriptor needs a rule in `udev/70-hypercolor.rules`. Grant the product,
never the vendor, and open only the node the transport uses.

| Descriptor opens | Grant |
| --- | --- |
| hidraw or hidapi, vendor makes no input devices | `hidraw` by product |
| hidraw or hidapi, vendor makes input devices | `hidraw` by product **and interface**, no `usb` rule |
| `UsbHid`, `UsbControl`, `UsbBulk`, `UsbVendor`, `DriverUsb`, or a `Direct` intent | `usb` device node by product |
| `UsbSerial` | `tty` by product |
| SMBus | Covered by the general `/dev/i2c-*` rule |

Vendors with input devices are listed in `INPUT_DEVICE_VENDORS` in
`crates/hypercolor-hal/tests/udev_rules_tests.rs`. Add yours if any product
under the vendor ID is a keyboard, mouse, headset, or receiver, even when the
one you are porting is not.

Forms, one per line in the rules file:

```udev
# Input device, HID interface 0
SUBSYSTEM=="hidraw", ATTRS{modalias}=="usb:v1532p0044d*ic03isc*ip*in00", MODE="0660", GROUP="users", TAG+="uaccess"

# Controller with no input function
SUBSYSTEM=="hidraw", ATTRS{idVendor}=="1b1c", ATTRS{idProduct}=="0c3f", MODE="0660", GROUP="users", TAG+="uaccess"

# USB device node, for transports that claim an interface
SUBSYSTEM=="usb", ENV{DEVTYPE}=="usb_device", ATTR{idVendor}=="1b1c", ATTR{idProduct}=="0c3f", MODE="0660", GROUP="users", TAG+="uaccess"

# Serial
SUBSYSTEM=="tty", ATTRS{idVendor}=="16d5", ATTRS{idProduct}=="2a01", MODE="0660", GROUP="users", TAG+="uaccess"
```

Mistakes that look right:

- `modalias` hex is uppercase and the interface is two digits. `idVendor` and
  `idProduct` are lowercase.
- `ATTRS{idVendor}` walks up the tree, so it also matches a device plugged into
  a hub from that vendor. `modalias` does not cross a hub.
- All `ATTRS` keys in one rule must match the same parent. `idProduct` lives on
  the USB device and `bInterfaceNumber` on the interface, so that pair in one
  rule never matches. Use `modalias`, or tag in one rule and grant in the next
  as the Corsair peripheral section does.
- Write access to the `usb` node is enough to detach `usbhid`. Never add one for
  an input device that opens through hidraw.
- When the lighting interface moves between firmware versions, match its shape.
  Corsair NXP grants interface 1 only while it has both an IN and an OUT
  endpoint, because older firmware puts a keyboard there.

## Checking

`just test-crate hypercolor-hal --test udev_rules_tests` runs the model in `tests/support/udev_model.rs` over every
descriptor. When a grant is missing, the failure prints the rule to add. On an
input device, a grant that reaches an interface no descriptor opens fails too.

On a real device:

```bash
just udev-install
lsusb -v -d <vid>:<pid>
udevadm info -a -n /dev/hidrawN
```

Unplug and replug before you decide a rule does not work. The `uaccess` tag
gives the person logged in at the computer an ACL, which `ls -l` shows as a `+`
after the mode. It works only in a file that sorts before `73-seat-late.rules`,
and the udev tests hold every rules file to that. `GROUP="users"` covers a
daemon with no local session, such as one started over SSH. "Check your access"
in `docs/content/hardware/usb-devices.md` has the whole account.

## Proving the interface is safe

Do not infer an interface's role from the fact that lighting works on it. The
Blade laptops took lighting as control transfers on interface 2, and `lsusb`
dumps later showed that interface is a live HID mouse. Before you pick a
transport for an input device:

1. Read the interface descriptors and the report descriptor of the interface you
   want. A usage page of `0x0001` with usage `0x02` or `0x06` is a mouse or a
   keyboard.
2. If lighting shares that interface, use `UsbHidApi` with a feature report, pin
   the usage page and usage, and say in the rule's comment that the grant exposes
   that collection.
3. Prefer a vendor-only interface when there is a choice, even if other software
   uses the shared one.
4. If older firmware answers on a different channel, consider staying
   write-only. The Corsair NXP path never reads.
5. Write the input-safety test before the encoder.
