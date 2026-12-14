# Redmi Note 6 Pro (`tulip`)

Notes on the port to the Redmi Note 6 Pro: what the phone needs that the other
devices do not, what has been tried on it, and what to keep in mind before
starting Skyward on it. The device file is [`tulip.toml`](tulip.toml).

## Status

Tried on the phone with an unofficial LineageOS 24 build (Android 17,
`24-20261212-UNOFFICIAL-tulip`) installed.

Works on the phone:

- the screen, through the framebuffer device, and the touchscreen;
- decrypting `/data` (file-based encryption) through Keymaster 3.0, from the
  screen and from the command line;
- MTP: the internal storage shows up once `/data` is open, and files copied
  both ways match; the SD card and an OTG drive show up as storages of their
  own, read only, also while `/data` is locked;
- adb, and adbd coming back after the port switches to `mtp,adb`;
- Wi-Fi: scanning, joining, DHCP and the internet check;
- vibration: the click, the ticks and the strength slider;
- the status bar beside the notch, and the About page (storage, battery,
  verified boot);
- installing LineageOS's own zip over adb sideload, over the same build: the
  script rewrites super's partitions and `boot`, `recovery` is left as it was,
  and the system starts after;
- backup of boot, vbmeta, super's partitions, the modem's (EFS) and `/data`
  to internal storage, verified; the boot part restored from it, and the
  partitions read back the same;
- wiping the cache partition and the caches in `/data`;
- the screenshot (Power and Vol−), the terminal, the file manager (a folder
  and a file made, edited, renamed and deleted), exporting logs, the
  language, time zone and brightness settings;
- mounting: `product`, `odm` and `system_ext` unmount and mount again;
  `system` and `vendor` stay up, the phone's own services that run from them
  (Keymaster, Wi-Fi, the modem's) holding them, as the page says;
- userspace fastbootd, when misc asks for it (`fastboot getvar` answers with
  `is-userspace: yes`), and leaving it back to the recovery;
- the reboot menu's System, Bootloader and Power off;
- decrypting `/data` with the screen lock's PIN;
- the SD card (exFAT, shown read only) and a USB drive, mouse and keyboard on
  OTG;
- Wi-Fi with a random MAC address per network, auto-join and the saved
  networks page; adb over the WLAN, and its `adb connect` line as a QR code
  that a phone's camera reads;
- the notification shade and control centre pulled from the status bar;
- stopping charging at a level: `charging_enabled` of the `battery` supply
  sets the charger's input suspend, the battery then reports `Discharging`
  and `usb` goes offline though its cable stays in, so Skyward reads the
  cable from `usb/present` while charging is held;
- the flashlight at a chosen strength: the `flashlight` LED takes its
  current in mA, up to 255, and writes it to both `led:torch_*` channels;
- the notification LED (`red`, `green`, `blue`), the hardware test's
  screen colours, a file's SHA-256 and extracting a zip;
- written to `recovery` with `fastboot flash recovery`: it starts with Vol+
  and Power and from `adb reboot recovery`; the reboot menu's Recovery and
  Fastboot, `adb reboot fastboot` and `fastboot reboot recovery` all come
  back to it.

Not tried yet: unlocking with a password or a pattern, restoring the
system's or the data partition's parts of a backup, and EDL.

Known gaps:

- `skyward capture` needs DRM and fails on this kernel; read
  `/dev/graphics/fb0` instead (1088 px stride, two frames high).
- `wlan_mac.bin` is not on `persist` on the phone it was tried on, so the WLAN
  driver starts with its own default MAC address; Skyward sets the one each
  network uses.
- The battery driver reports one charge cycle; that is what the kernel says.
- The accelerometer and the light and proximity sensors are behind the ADSP
  sensor hub, which only Android talks to, so the hardware test leaves them
  out.
- The charge limit holds only while Skyward runs: leaving it turns charging
  back on.
- LineageOS builds whose `system` image has no free room fail to put
  `addon.d` back after an install (`cp: short write: No space left on
  device`), and leave `50-lineage.sh` empty; any recovery hits this, and the
  build should keep some room in `system`.
- Userspace fastboot lives in the recovery partition. Where that holds
  postmarketOS (see Partition layouts), the reboot menu's Fastboot is refused and
  says why. **`adb reboot fastboot` is not**: Android 17's adbd runs
  `reboot fastboot` itself, and init writes `boot-recovery --fastboot` to
  misc and restarts into the recovery partition, so postmarketOS starts, and
  keeps starting until misc is cleared. Use `adb reboot bootloader`. If it
  happened, hold Vol− and Power for the bootloader, `fastboot boot` the image
  (it opens in fastbootd, as misc asks), and choose Enter recovery, which
  clears misc.

## What is different about the phone

- **No slots, header version 0.** `boot` and `recovery` are single partitions,
  and the recovery image carries its own kernel command line with the DTB
  appended to the kernel. `skyward-pack` reads and writes images with header
  versions 0 to 2 and adds `kernel_args` from the device file to the command line.
- **Retrofit dynamic partitions.** There is no `super` partition: the ROM's
  logical partitions live in `system` and `vendor` (and `cust` on the stock
  layout), with the metadata at the start of `system`. The image's command line
  says so with `androidboot.super_partition=system`; Skyward follows it and
  reads the names of super's block devices from the metadata.
- **`/metadata` is on `logdump`**, as the recovery's own fstab says.
- **Installing over the running system.** Without slots, an install script
  writes the very partitions the phone's own services (modem, Wi-Fi, keys)
  run from. Skyward keeps their files in memory, lets the mounts go and
  renames their device-mapper devices to `<name>-held`, so the script maps
  super's partitions afresh under their own names. LineageOS's recovery has
  `/firmware` as a link to `/vendor/firmware_mnt`, so the modem partition is
  not bound over it a second time.
- **No KMS.** The MDSS display driver of the SDM660 family has only fbdev, so
  Skyward draws into `/dev/graphics/fb0` and pans between two frames. The
  backlight is the LED `lcd-backlight` under `/sys/class/leds`.
- **Keymaster 3.0 over HIDL** instead of KeyMint; the vendor's service runs from
  the installed system's `vendor`.
- **SELinux is permissive** in the recovery (`androidboot.selinux=permissive`):
  LineageOS's policy keeps the recovery enforcing, and the loop driver and the
  vendor's key services are refused there.
- **ERM vibration motor.** The waveforms qti-haptics keeps do not move the motor
  noticeably, so the click and ticks are a constant drive (`click_ms`,
  `tick_ms`), with the lightest strength at 0.6 of the full drive.
- **Notch.** The status bar keeps clear of the cutout given in the device file,
  taken from LineageOS's `config_mainBuiltInDisplayCutout`.
- **Modem and Wi-Fi.** The WLAN firmware runs on the modem, so the recovery
  starts the modem's own services (`qrtr-ns`, `rmt_storage`, `tftp_server`,
  `pd-mapper`, `pm-service`, `pm-proxy`, `cnss-daemon`) before writing `ON` to
  `/dev/wlan`. The vendor binaries need `libvndksupport.so` from the installed
  system, and `wpa_supplicant` hangs in binder unless the recovery's own
  `/system/lib64` comes first in its library path.

## Building the image

There is no Xiaomi full package for this phone that has a suitable recovery
(the last MIUI is Android 9 without dynamic partitions), so `skyward-pack stock`
is not used. The base is the `recovery.img` of a LineageOS build for tulip;
the one tried was built from
[any444v/device_xiaomi_tulip](https://github.com/any444v/device_xiaomi_tulip)
(`lineage-24.0`), SHA-256
`69d0bb8cb417e7811d235f5c5d282229eddcf96d94ff833935444b113ad12d9f`.
Put it at `target/stock/tulip/recovery.img` and pack as for any other phone:

```sh
target/release/skyward-pack recovery \
  --stock target/stock/tulip/recovery.img \
  --binary target/aarch64-linux-android/release/skyward \
  --system-init target/system-init/aarch64-linux-android/release/system-init \
  --config devices/tulip.toml \
  --font resources/fonts/MiSansVF.ttf \
  --mono resources/fonts/KirkMono-Regular.ttf \
  --mono-license resources/fonts/KirkMono-OFL.txt \
  --out target/skyward-tulip.img
```

## Starting it

With Vol− and Power held the phone is in fastboot; start the image without
writing it:

```sh
fastboot boot target/skyward-tulip.img
```

## Partition layouts

The device file is for the stock layout, with Skyward written to `recovery`:

```sh
fastboot flash recovery target/skyward-tulip.img
```

Super's block devices are read from its metadata, so `system + vendor + cust`
is found as well as `system + vendor`. The bootloader's `fastboot reboot
recovery` only restarts the phone; start the recovery with Vol+ and Power, or
`adb reboot recovery` from the system.

`[partitions] foreign = ["pmos"]` leaves alone the partition a phone that
dual-boots postmarketOS keeps its root in (the one that was `cust`); the stock
layout has none. The phone the port was made on is laid out that way, with
super built from `system` and `vendor` only.

**With postmarketOS's kernel in `recovery`** (started with Vol+ and Power),
add `"recovery"` to `foreign` before building, and start Skyward only with
`fastboot boot`: backup and restore then leave `recovery` alone, and the
reboot menu's Fastboot, which would start postmarketOS, is refused.

What the image needs from the installed system, whatever the layout:

- **a ROM with retrofit dynamic partitions** (Android 10 and later builds
  for tulip that put super in `system`). With an ext4 `system`, as MIUI and the
  older non-dynamic ROMs have, Skyward cannot mount the system or vendor,
  and with them it loses Keymaster, the modem and Wi-Fi. This has not been tried.
- **file-based encryption.** Full-disk encryption, as MIUI used, is not
  supported.

## Partitions never to format

`persist`, `modemst1`, `modemst2`, `fsg` and `devinfo` hold the calibration, the
EFS with the IMEI, and the unlock state. The EFS backup in the device file takes
`modemst1`, `modemst2`, `fsg`, `fsc` and `persist`; keep a copy of it off the phone.
