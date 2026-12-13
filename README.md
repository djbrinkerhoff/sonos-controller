# Sonos controller for M5Stack Tab5

A standalone touchscreen remote for Apple Music and Sonos Radio favorites. The Tab5 talks to speakers on the home network. Use the Sonos app to link the services and save favorites.

The application is written in Rust. ESP-IDF 5.5.3 still builds the bootloader, the Tab5 board support package, LVGL, the C6 Wi-Fi transport and the signed firmware image. The thin [C bridge](firmware/main/bridge.c) exposes SDK macros, inline hardware calls, interrupt handling and variadic logging to Rust.

## Validation status

The Rust application builds for both supported P4 revisions. Host tests exercise playback requests, grouping, battery accounting, artwork and the real LVGL screens with simulated touch input. The Rust build still needs testing on a physical Tab5. Measurements and listening tests in [HANDOFF.md](HANDOFF.md) describe the earlier firmware.

## Using the controller

- **Settings** opens on first boot. Enter a 2.4 GHz Wi-Fi network and optionally a speaker IP. The controller uses remembered speakers, SSDP and mDNS to find the household. Change a saved network with Edit and the four-digit passcode. Set `CONFIG_TAB5_SETTINGS_PASSCODE` in menuconfig. The default is `1234`.
- **Playing** shows artwork, track progress, play or pause, supported skips, mute and volume. With several rooms selected, the main slider controls the group. TV and line-in sources have fallback labels.
- **Favorites** shows playable Apple Music and Sonos Radio entries based on the household's service IDs. Starting an album or playlist replaces the current queue. Radio starts as a stream. After a timeout, check the speaker state before trying again.
- **Queue** shows up to 50 tracks around the current item. Tap a row to play it. Queue editing and full-library browsing are outside this version.
- **Rooms** highlights the current group. Tap another room to join it, or tap a highlighted room to remove it. One stays selected. Each selected room has a slider. Use **Save group** to name the current group, then tap the name to recall it. Up to eight names are stored. Reusing a name replaces that group.

In menuconfig under **Tab5 screen**, `CONFIG_TAB5_DEFAULT_ROOM` selects a startup room by name. A nonzero `CONFIG_TAB5_START_VOLUME` sets the volume when starting a favorite there while idle. Active or transitioning playback retains its level.

The screen dims and turns off after inactivity. A tap or motion wakes it. In deeper battery sleep, lift the controller to wake it. Deep sleep of the display requires a working motion sensor and battery power. Standby also requires idle playback. Wi-Fi reconnects on wake.

## Build

Use Bash on macOS or Linux with Git, Python 3, a host C compiler, libclang, curl and the ESP-IDF build prerequisites. On macOS the scripts look for libclang in the selected Xcode toolchain. Set `LIBCLANG_PATH` to the directory containing the library if needed. Run commands from the repository root.

```sh
bash tools/bootstrap.sh
```

Bootstrap installs ESP-IDF and rustup under `.tools/`, applies the two P4 display patches in `tools/patches/` and installs the nightly pinned in [rust-toolchain.toml](firmware/main/rust-toolchain.toml). IDF Component Manager fetches the versions in [dependencies.lock](firmware/dependencies.lock). The first build needs network access. On sandboxed macOS, Component Manager also needs process inspection.

For a device already receiving signed updates, restore its existing key to `firmware/keys/ota_signing_key.pem`. For a new installation, generate one once and back it up privately.

```sh
bash tools/ota_key.sh
bash tools/idf.sh build
```

The output is `firmware/build/sonos_controller.bin`. CMake runs Cargo with the locked dependencies, builds Rust's standard library for `riscv32imafc-esp-espidf` and generates bindings using that build's SDK headers and configuration. The project can be built without a connected Tab5.

**Identify the ESP32-P4 chip revision before flashing.** The default targets pre-3.0 silicon with a minimum revision of 1.0. It cannot run on 0.x or 3.x. The panel revision is independent. Use this separate build for a verified P4 3.x device.

```sh
bash tools/idf.sh -B build-rev3 -D SDKCONFIG=sdkconfig.rev3.local \
  -D 'SDKCONFIG_DEFAULTS=sdkconfig.defaults;sdkconfig.rev3' build
```

## Tests

The protocol, artwork, battery and screen policy tests can run without ESP-IDF. The Python probe tests use the standard library.

```sh
bash tools/bootstrap-rust.sh
bash tools/test_core.sh
python3 -m unittest discover -s tests -p 'test_*.py'
```

After configuring the firmware once to download managed components, run the optional LVGL test with CMake and libclang available. The test uses the same widgets, fonts and CPU rotation as the device. It drives a portrait framebuffer with simulated touch input, synthetic speakers and a 1,000-item catalog. It sends no network requests.

```sh
bash tools/test_core.sh --features ui-test
```

Set `TAB5_RENDER_DIR` to an existing directory to keep the test frames as 1280 × 720 RGB565 files. Keep generated images in `artifacts/`.

The [read-only compatibility probe](docs/probe.md) can check a household separately. Its reports contain private room and resource metadata.

```sh
python3 tools/sonos_probe.py --report artifacts/sonos-probe.json
```

## Installation and updates

1. Connect the Tab5 USB-C device port with a data cable. Use the ESP-IDF Python environment to run `python -m esptool --chip esp32p4 --port PORT chip_id`.
2. Before the first write, keep a private backup with `python -m esptool --chip esp32p4 --port PORT read_flash 0 0x1000000 artifacts/tab5-original.bin`. Create the `artifacts` directory first.
3. Use the matching build's bootloader, partition table, OTA data and application for the initial USB installation. The default command is `bash tools/idf.sh -p PORT flash`. For revision 3, reuse the revision 3 build arguments above with `-p PORT flash` in place of `build`. Preserve existing NVS and factory data. The C6 has separate firmware.
4. After setup, verify touch alignment and low-volume playback. Check both source types, group changes, external updates, reconnects, charging, real tap and motion wake, and a signed update with rollback before relying on the port.

The two app slots are each `0x4F0000` bytes. Updates use software RSA signing with hardware secure boot and flash encryption left off. Credentials remain in ordinary NVS. Protect the signing key and use the controller only on a trusted network.

For an installed **default revision** build, `bash tools/ota.sh <tab5-ip>` builds and uploads an update. For a **revision 3** device, build the matching image first and upload that exact file.

```sh
curl --fail --data-binary @firmware/build-rev3/sonos_controller.bin http://TAB5_IP:3400/ota
```

ESP-IDF verifies the signature before selecting the new boot slot. The controller confirms a pending image after it starts the update server and reads the room topology and favorites successfully. A reset before confirmation triggers rollback. Losing the matching signing key requires a new USB installation.

## Development diagnostics

Normal builds serve Sonos notifications and signed OTA on port 3400. The development endpoints are unauthenticated and disabled by default. Enable them only on a trusted test network with `CONFIG_TAB5_DIAGNOSTICS`. For a separate development build on the default P4 revision, use the following command.

```sh
bash tools/idf.sh -B build-diagnostics -D SDKCONFIG=sdkconfig.diagnostics.local \
  -D 'SDKCONFIG_DEFAULTS=sdkconfig.defaults;sdkconfig.diagnostics' build
```

This configuration also enables lightweight IDF heap checks. Use `/log`, `/tasks`, `/perf`, `/perf?heap=1`, `/crash`, `/touch`, `/screenshot` and `/panel` to inspect the controller. The development build allows remote input, view changes and power controls. The crash report is read-only. Optional LVGL profiling requires the built-in profiler.

The existing `sdkconfig.scan` and `sdkconfig.ssdp` overlays are for board bring-up. The scan build skips the UI. The discovery build forgets saved speaker addresses at boot and keeps Wi-Fi credentials. Give each overlay its own build directory and SDK configuration.

## Code map

- [Sonos client](firmware/main/src/sonos) handles SOAP, XML, groups, favorites and queue operations. [Discovery](firmware/main/src/discovery.rs) parses SSDP and mDNS replies.
- [Battery](firmware/main/src/battery.rs), [artwork](firmware/main/src/art.rs), [screen policy](firmware/main/src/screen.rs) and [shared state](firmware/main/src/model.rs) run without the device SDK.
- [Device layer](firmware/main/src/device) owns FreeRTOS tasks, display and touch, networking, storage, OTA and vendor calls. [UI](firmware/main/src/device/ui) applies messages on the LVGL task.
- [Board notes](docs/tab5-board.md) cover the P4, display, C6 and pinned dependencies. [PLAN.md](PLAN.md) records the original product choices.

UI fonts are generated from Inter and the LVGL Font Awesome subset by `tools/gen_fonts.sh`. Managed components and Rust dependencies retain their upstream licenses.
