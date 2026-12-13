// Only macros, inline functions and ABI glue that cannot be called directly from Rust.
#include "bridge.h"
#include "esp_log.h"
#include "esp_lcd_panel_commands.h"
#include "hal/axi_icm_ll.h"
#include "hal/mipi_dsi_host_ll.h"
#include <stdio.h>
#include <stdarg.h>

void tab5_log(const char *text) { ESP_LOGI("controller", "%s", text); }
void tab5_lv_copy(void *dst, const void *src, size_t len) { lv_memcpy(dst, src, len); }

// va_list is target-specific. Only the formatted bytes cross the ABI.
extern void tab5_append_log(const char *, size_t);
static vprintf_like_t console;
static int copy_log(const char *fmt, va_list args) {
    char line[384];
    va_list copy;
    va_copy(copy, args);
    int n = vsnprintf(line, sizeof line, fmt, copy);
    va_end(copy);
    if (n > 0) tab5_append_log(line, (size_t)n < sizeof line ? (size_t)n : sizeof line - 1);
    return console ? console(fmt, args) : n;
}
void tab5_capture_logs(void) { console = esp_log_set_vprintf(copy_log); }
esp_err_t tab5_wifi_init(void) {
    wifi_init_config_t cfg = WIFI_INIT_CONFIG_DEFAULT();
    return esp_wifi_init(&cfg);
}
httpd_config_t tab5_httpd_defaults(void) {
    httpd_config_t cfg = HTTPD_DEFAULT_CONFIG();
    return cfg;
}
lvgl_port_cfg_t tab5_lvgl_defaults(void) {
    lvgl_port_cfg_t cfg = ESP_LVGL_PORT_INIT_CONFIG();
    return cfg;
}
BaseType_t tab5_start_task(TaskFunction_t entry, const char *name, uint32_t stack, UBaseType_t priority) {
    return xTaskCreate(entry, name, stack, NULL, priority, NULL);
}
RTC_NOINIT_ATTR tab5_charge_t tab5_charge;
RTC_NOINIT_ATTR uint32_t tab5_cpu_next_boot;
const st7123_lcd_init_cmd_t tab5_disp_on = { LCD_CMD_DISPON, NULL, 0, 20 };

void tab5_command_mode(void) {
    mipi_dsi_host_ll_enable_video_mode(&MIPI_DSI_HOST, false);
    mipi_dsi_host_ll_set_clock_lane_state(&MIPI_DSI_HOST, MIPI_DSI_LL_CLOCK_LANE_STATE_LP);
}
void tab5_stream_priority(uint8_t priority) {
    axi_icm_ll_set_dw_gdma_qos_arbiter_prio(0, 0, priority);
    axi_icm_ll_set_dw_gdma_qos_arbiter_prio(1, 0, priority);
}
extern __attribute__((weak)) volatile uint32_t esp_lcd_dpi_underruns;
uint32_t tab5_underruns(void) {
    return &esp_lcd_dpi_underruns ? esp_lcd_dpi_underruns : 0;
}
SemaphoreHandle_t tab5_semaphore(void) { return xSemaphoreCreateBinary(); }
static bool IRAM_ATTR rotated(ppa_client_handle_t client, ppa_event_data_t *event, void *semaphore) {
    BaseType_t woken = pdFALSE;
    xSemaphoreGiveFromISR((SemaphoreHandle_t)semaphore, &woken);
    return woken == pdTRUE;
}
const ppa_event_callbacks_t tab5_ppa_callbacks = { .on_trans_done = rotated };
