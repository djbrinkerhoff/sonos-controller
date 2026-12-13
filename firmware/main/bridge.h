#pragma once
#include "sdkconfig.h"
#include "bsp/esp-bsp.h"
#include "bsp/m5stack_tab5.h"
#include "bsp/touch.h"
#include "driver/gpio.h"
#include "driver/i2c_master.h"
#include "driver/jpeg_decode.h"
#include "driver/ppa.h"
#include "bmi270.h"
#include "esp_io_expander.h"
#include "esp_lvgl_port.h"
#include "esp_lcd_mipi_dsi.h"
#include "esp_lcd_panel_interface.h"
#include "esp_lcd_panel_io.h"
#include "esp_lcd_panel_ops.h"
#include "esp_lcd_st7123.h"
#include "esp_lcd_touch_st7123.h"
#include "esp_lcd_touch_gt911.h"
#include "esp_sleep.h"
#include "esp_pm.h"
#include "esp_system.h"
#include "esp_private/panic_internal.h"
#include "riscv/rvruntime-frames.h"
#include "esp_timer.h"
#include "esp_cache.h"
#include "esp_app_desc.h"
#include "esp_ota_ops.h"
#include "esp_heap_caps.h"
#include "esp_event.h"
#include "esp_http_client.h"
#include "esp_http_server.h"
#include "esp_crt_bundle.h"
#include "esp_netif.h"
#include "esp_wifi.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include "freertos/queue.h"
#include "freertos/event_groups.h"
#include "freertos/semphr.h"
#include "nvs_flash.h"
#include "nvs.h"
#include "ui.h"
#include "misc/lv_profiler_builtin_private.h"

void tab5_log(const char *text);
void tab5_capture_logs(void);
void tab5_lv_copy(void *dst, const void *src, size_t len);
// Bindings for function-like macros, C initializers and inline IDF calls.
esp_err_t tab5_wifi_init(void);
httpd_config_t tab5_httpd_defaults(void);
lvgl_port_cfg_t tab5_lvgl_defaults(void);
void tab5_command_mode(void);
void tab5_stream_priority(uint8_t priority);
uint32_t tab5_underruns(void);
SemaphoreHandle_t tab5_semaphore(void);
extern const ppa_event_callbacks_t tab5_ppa_callbacks;
extern const st7123_lcd_init_cmd_t tab5_disp_on;
extern uint32_t tab5_cpu_next_boot;
BaseType_t tab5_start_task(TaskFunction_t entry, const char *name, uint32_t stack, UBaseType_t priority);
enum {
#ifdef CONFIG_TAB5_DIAGNOSTICS
    TAB5_DIAGNOSTICS = 1,
#else
    TAB5_DIAGNOSTICS = 0,
#endif
    TAB5_SYNC_WRITE = ESP_CACHE_MSYNC_FLAG_DIR_C2M | ESP_CACHE_MSYNC_FLAG_UNALIGNED,
    TAB5_SYNC_READ = ESP_CACHE_MSYNC_FLAG_DIR_M2C | ESP_CACHE_MSYNC_FLAG_UNALIGNED,
#ifdef CONFIG_BSP_LCD_USE_DMA2D
    TAB5_DMA2D = 1,
#else
    TAB5_DMA2D = 0,
#endif
#ifdef CONFIG_TAB5_I2C_SCAN
    TAB5_SCAN = 1,
#else
    TAB5_SCAN = 0,
#endif
#ifdef CONFIG_TAB5_FORGET_SPEAKERS
    TAB5_FORGET = 1,
#else
    TAB5_FORGET = 0,
#endif
#ifdef CONFIG_TAB5_MOTION_LOG
    TAB5_MOTION_LOG = 1,
#else
    TAB5_MOTION_LOG = 0,
#endif
    TAB5_TOUCH_A = ESP_LCD_TOUCH_IO_I2C_ST7123_ADDRESS,
    TAB5_TOUCH_B = ESP_LCD_TOUCH_IO_I2C_GT911_ADDRESS_BACKUP,
    TAB5_TOUCH_INT = BSP_LCD_TOUCH_INT,
    TAB5_GOT_IP = IP_EVENT_STA_GOT_IP,
    TAB5_DISCONNECTED = WIFI_EVENT_STA_DISCONNECTED
};
typedef struct { uint32_t magic; float percent; } tab5_charge_t;
extern tab5_charge_t tab5_charge;
