# M5Stack Tab5 board setup

The ESP32-P4 runs the Rust application. A separate ESP32-C6 provides 2.4 GHz Wi-Fi over SDIO. See the [build and installation instructions](../README.md) before connecting a device. The Rust firmware still needs a hardware run.

## Build and silicon

[Component constraints](../firmware/main/idf_component.yml) and [dependencies.lock](../firmware/dependencies.lock) select the Tab5 BSP 1.3.1, LVGL 9.4.0, ESP LVGL port 2.6.2, ESP-Hosted 1.4.0 and ESP Wi-Fi Remote 0.8.5. Bootstrap pins ESP-IDF 5.5.3 and applies the PPA rotation fix and DPI underrun counter under [tools/patches](../tools/patches). Keep these versions together when reproducing a build.

The [defaults](../firmware/sdkconfig.defaults) select 16 MB flash at 80 MHz, PSRAM at 200 MHz and a 1 kHz FreeRTOS tick. The original unit has P4 revision 1.3. This configuration requires revision 1.0 or newer in the pre-3.0 series. A P4 revision 3.x needs the [separate overlay](../firmware/sdkconfig.rev3). Check the chip revision independently of the display model.

IDF controls the linker and [partition layout](../firmware/partitions.csv). Cargo uses the pinned [toolchain](../firmware/main/rust-toolchain.toml) and builds a static library. Each IDF build directory gets its own Cargo target directory and bindings to that configuration's headers. Keep the NVS, PHY and factory partitions in place.

## Display and touch

[Display startup](../firmware/main/src/device/display/mod.rs) enables the LCD and touch rails, waits for a touch controller to respond on I²C, starts the LVGL port and takes the display lock. The [panel driver](../firmware/main/src/device/display/panel.rs) uses the BSP's public `bsp_display_new_with_handles` and `bsp_touch_new` APIs. Rust retains the DSI bus and panel IO handles, supplies two 50-line RGB565 draw buffers, attaches touch and sets the LVGL rotation to 90°. This presents the native 720 × 1280 panel as 1280 × 720.

| Controller detected by the BSP | Panel path |
| --- | --- |
| ST712x, firmware byte 1 | ST7121 initialization through the ST7123 driver, 965 Mbps per lane |
| ST712x, firmware byte 3 | ST7123 with standard BSP timing |
| GT911 | ILI9881C with GT911 touch |

The P4's pixel processing accelerator (PPA) rotates one band at a time. A rejected submission falls back to software. If an accepted transfer fails to signal completion for one second, the controller restarts in CPU rotation mode to avoid reusing a buffer that DMA may still be writing.

On the original ST7121, touch stops when video stops. A dark screen initially keeps the stream running for tap wake. With a working BMI270 and battery power, deeper sleep turns off the display and releases the ST7121 DPI driver. Motion wakes the unit, recreates the stream and redraws the screen before raising brightness. Other panels retain their DPI driver. Validate the actual image, touch and pickup wake on each hardware variant.

## Power and networking

The [controller task](../firmware/main/src/device/worker.rs) enables C6 power through the BSP, then restores charger outputs on the I/O expander. The [power monitor](../firmware/main/src/device/power.rs) reads the INA226 at address `0x41`. Standby stops Wi-Fi, checks the motion sensor and battery current at 200 ms intervals, and restarts Wi-Fi on wake. The C6 stays powered.

[Wi-Fi initialization](../firmware/main/src/device/network.rs) uses ESP-Hosted with a 40 MHz four-bit SDIO link. The Tab5 wiring differs from common P4 evaluation boards.

| Function | GPIO |
| --- | --- |
| Clock | 12 |
| Command | 13 |
| Data 0, 1, 2, 3 | 11, 10, 9, 8 |
| C6 reset | 15 |

The C6 has separate firmware. For a missing serial port, check the USB-C device port and use a data-capable cable. For display bring-up, the `sdkconfig.scan` overlay logs the I²C bus at each power stage and leaves the UI off.

## Source references

- [ESP Component Registry: m5stack_tab5 1.3.1 README and dependencies](https://components.espressif.com/components/espressif/m5stack_tab5/versions/1.3.1/readme)
- [ESP Component Registry: m5stack_tab5 1.3.1 API](https://components.espressif.com/components/espressif/m5stack_tab5/versions/1.3.1/api?language=en)
- [Official BSP display implementation](https://github.com/espressif/esp-bsp/blob/master/bsp/m5stack_tab5/src/bsp_display.c)
- [Official BSP public board header](https://github.com/espressif/esp-bsp/blob/master/bsp/m5stack_tab5/include/bsp/m5stack_tab5.h)
- [Official BSP component manifest](https://github.com/espressif/esp-bsp/blob/master/bsp/m5stack_tab5/idf_component.yml)
- [M5Stack UserDemo app component manifest](https://github.com/m5stack/M5Tab5-UserDemo/blob/main/platforms/tab5/main/idf_component.yml)
- [M5Stack UserDemo sdkconfig defaults](https://github.com/m5stack/M5Tab5-UserDemo/blob/main/platforms/tab5/sdkconfig.defaults)
- [M5Stack UserDemo setup and flashing instructions](https://docs.m5stack.com/en/esp_idf/m5tab5/userdemo)
- [M5Stack C6 Wi-Fi module firmware recovery](https://docs.m5stack.com/en/guide/restore_factory/m5tab5_c6_wifi)
