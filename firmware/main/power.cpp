#include "power.hpp"
#include "battery_model.hpp"
#include "bsp/m5stack_tab5.h"
#include "bmi270.h"
#include "driver/i2c_master.h"
#include "esp_io_expander.h"
#include "esp_err.h"
#include "esp_log.h"
#include "esp_attr.h"
#include "esp_sleep.h"
#include "esp_system.h"
#include "esp_timer.h"
#include "driver/gpio.h"
#include "freertos/semphr.h"
#include "freertos/FreeRTOS.h"
#include "freertos/task.h"
#include <algorithm>
#include <atomic>
#include <cmath>


namespace {
const char* TAG="power";
// PI4IOE5V6408 "io_expander1" charger pins. Pin 4 is PWROFF_PULSE (driving
// it powers the device off) and pins 0/3 are owned by the BSP, so only 5,
// 6 and 7 are touched here.
constexpr uint32_t PIN_CHG_STAT=IO_EXPANDER_PIN_NUM_6; // input, high = charging
constexpr uint32_t PIN_QC_EN=IO_EXPANDER_PIN_NUM_5;    // output, low = quick charge
constexpr uint32_t PIN_CHG_EN=IO_EXPANDER_PIN_NUM_7;   // output, high = charge enabled

// INA226 monitor for the 2-cell battery pack (shunt 5 mOhm).
constexpr uint8_t INA226_ADDR=0x41;
constexpr uint8_t REG_CONFIG=0x00, REG_SHUNT=0x01, REG_BUS=0x02;
constexpr uint16_t INA226_CONFIG=0x4727; // 16x averaging, 1.1 ms conversions, continuous
constexpr int I2C_TIMEOUT_MS=100;

std::atomic<esp_io_expander_handle_t> expander{nullptr};
std::atomic<i2c_master_dev_handle_t> ina226{nullptr};
// Power measurements and standby switch the INA226 to shunt-only conversions;
// a battery read in between would see a stale bus voltage (once, "no pack").
SemaphoreHandle_t ina_lock=nullptr;
struct InaLock {
    InaLock() { if(ina_lock) xSemaphoreTake(ina_lock,portMAX_DELAY); }
    ~InaLock() { if(ina_lock) xSemaphoreGive(ina_lock); }
};
BatteryModel model;  // under ina_lock: battery_read() and standby (from /power too) both feed it
std::atomic<bool> external_power{false};
// The counted charge survives a software restart (an OTA, a panic) in RTC
// memory; a cold boot starts over from voltage.
constexpr uint32_t CHARGE_MAGIC=0x43484731;  // "CHG1"
struct SavedCharge { uint32_t magic; float percent; };
RTC_NOINIT_ATTR SavedCharge saved_charge;
void save_charge() {
    if(model.charge()<0) { saved_charge.magic=0; return; }
    saved_charge.percent=static_cast<float>(model.charge());
    saved_charge.magic=CHARGE_MAGIC;
}
int64_t now_ms() { return esp_timer_get_time()/1000; }

esp_err_t ina_write(uint8_t reg, uint16_t value) {
    auto dev=ina226.load();
    if(!dev) return ESP_ERR_INVALID_STATE;
    uint8_t data[3]={reg,static_cast<uint8_t>(value>>8),static_cast<uint8_t>(value)};
    return i2c_master_transmit(dev,data,sizeof(data),I2C_TIMEOUT_MS);
}
esp_err_t ina_read(uint8_t reg, uint16_t* value) {
    auto dev=ina226.load();
    if(!dev) return ESP_ERR_INVALID_STATE;
    uint8_t data[2];
    esp_err_t result=i2c_master_transmit_receive(dev,&reg,1,data,sizeof(data),I2C_TIMEOUT_MS);
    if(result==ESP_OK) *value=static_cast<uint16_t>(data[0]<<8|data[1]);
    return result;
}
}
void power_init() {
    if(!ina_lock) ina_lock=xSemaphoreCreateMutex();
    const auto reset=esp_reset_reason();
    if(saved_charge.magic==CHARGE_MAGIC && std::isfinite(saved_charge.percent) &&
       reset!=ESP_RST_POWERON && reset!=ESP_RST_BROWNOUT) {
        model.restore(saved_charge.percent);
        ESP_LOGI(TAG,"Battery charge restored: %.1f%%",saved_charge.percent);
    }
    if(esp_io_expander_handle_t io=bsp_io_expander1_init()) {
        expander=io;
        // Restore the charger pins the expander reset made inputs: charge
        // enabled, quick charge enabled, status read back as an input. The
        // level is written before the direction so CHG_EN never glitches low.
        esp_err_t result=esp_io_expander_set_output_mode(io,PIN_CHG_EN|PIN_QC_EN,IO_EXPANDER_OUTPUT_MODE_PUSH_PULL);
        if(result==ESP_OK) result=esp_io_expander_set_level(io,PIN_CHG_EN,1);
        if(result==ESP_OK) result=esp_io_expander_set_level(io,PIN_QC_EN,0);
        if(result==ESP_OK) result=esp_io_expander_set_dir(io,PIN_CHG_EN|PIN_QC_EN,IO_EXPANDER_OUTPUT);
        if(result==ESP_OK) result=esp_io_expander_set_dir(io,PIN_CHG_STAT,IO_EXPANDER_INPUT);
        if(result==ESP_OK) ESP_LOGI(TAG,"Charging pins restored: CHG_EN=1, QC enabled, CHG_STAT input");
        else ESP_LOGE(TAG,"Charging pin restore failed: %s",esp_err_to_name(result));
    } else ESP_LOGE(TAG,"IO expander 1 unavailable; charging pins not restored");

    i2c_master_bus_handle_t bus=bsp_i2c_get_handle();
    i2c_master_dev_handle_t dev=nullptr;
    i2c_device_config_t config={};
    config.dev_addr_length=I2C_ADDR_BIT_LEN_7;
    config.device_address=INA226_ADDR;
    config.scl_speed_hz=400000;
    if(!bus || i2c_master_bus_add_device(bus,&config,&dev)!=ESP_OK) {
        ESP_LOGE(TAG,"INA226 registration failed; battery readings disabled");
        return;
    }
    ina226=dev;
    if(esp_err_t result=ina_write(REG_CONFIG,INA226_CONFIG); result!=ESP_OK)
        ESP_LOGE(TAG,"INA226 configuration failed: %s",esp_err_to_name(result));
    else ESP_LOGI(TAG,"INA226 battery monitor configured");
}
Battery battery_read() {
    Battery battery;
    // Three readings 30 ms apart (each already a 16 x 1.1 ms average) even
    // out radio and backlight bursts.
    int mv=0, ma=0;
    {
        InaLock lock;
        for(int i=0;i<3;++i) {
            if(i) vTaskDelay(pdMS_TO_TICKS(30));
            uint16_t bus_raw, shunt_raw;
            if(ina_read(REG_BUS,&bus_raw)!=ESP_OK || ina_read(REG_SHUNT,&shunt_raw)!=ESP_OK) return battery;
            mv+=bus_raw*5/4;  // 1.25 mV LSB
            // Shunt LSB is 2.5 uV across 5 mOhm = 0.5 mA/LSB; M5Unified reports
            // the charge current as the negated shunt current.
            ma+=-static_cast<int16_t>(shunt_raw)/2;
        }
        battery.valid=true;
        battery.pack_mv=mv/3; battery.current_ma=ma/3;
        battery.present=model.update({battery.pack_mv,battery.current_ma},now_ms());
        save_charge();
        battery.percent=battery.present?model.percent():0;
        battery.voltage_percent=model.voltage_percent();
    }
    // CHG_STAT reads high on battery alone as well (measured: high while the
    // pack discharged 136 mA), so the current's direction decides. On battery
    // the device always draws 38 mA or more, so about 0 mA means USB power.
    const auto source=BatteryModel::source_for({battery.pack_mv,battery.current_ma});
    battery.charging=source==PowerSource::Charging;
    battery.external=!battery.present || source==PowerSource::External;
    external_power=battery.charging || battery.external;
    return battery;
}
bool power_external() { return external_power.load(); }
int power_measure_ma(int seconds, int* low, int* high) {
    InaLock lock;
    // Shunt only, 128 x 1.1 ms: back-to-back conversions cover the whole
    // window, so short radio bursts are counted in the average.
    if(ina_write(REG_CONFIG,0x4925)!=ESP_OK) return 0;
    vTaskDelay(pdMS_TO_TICKS(300));
    long long total=0; int count=0, lo=INT32_MAX, hi=INT32_MIN;
    const TickType_t end=xTaskGetTickCount()+pdMS_TO_TICKS(seconds*1000);
    while(xTaskGetTickCount()<end) {
        vTaskDelay(pdMS_TO_TICKS(142));
        uint16_t raw;
        if(ina_read(REG_SHUNT,&raw)!=ESP_OK) continue;
        const int ma=static_cast<int16_t>(raw)/2;  // discharge is positive here
        total+=ma; ++count; lo=std::min(lo,ma); hi=std::max(hi,ma);
    }
    ina_write(REG_CONFIG,INA226_CONFIG);
    if(low) *low=lo;
    if(high) *high=hi;
    return count?static_cast<int>(total/count):0;
}
namespace {
std::atomic<bool> motion_paused{false};
std::atomic<bool> standby_requested{false};
std::atomic<int> standby_limit_ms{0};
const char* standby_result="";
SemaphoreHandle_t standby_done=nullptr;

// Light-sleeps in 200 ms steps, checking the IMU after each, until the device
// moves or the touch controller signals. Wi-Fi must already be stopped: the
// C6 cannot reach a sleeping host. Measured 54 mA at the pack, against 80 mA
// awake at 40 MHz with the radio in modem sleep.
const char* run_standby(bmi270_handle_t* imu) {
    InaLock lock;  // shunt-only conversions for the whole standby
    float bx=0,by=0,bz=0;
    if(bmi270_get_acce_data(imu,&bx,&by,&bz)!=ESP_OK) return "imu unavailable";
    // ST712x INT idles high; wake on it only if it is not already asserted.
    const bool touch_wake=gpio_get_level(BSP_LCD_TOUCH_INT)==1;
    if(touch_wake) { gpio_wakeup_enable(BSP_LCD_TOUCH_INT,GPIO_INTR_LOW_LEVEL); esp_sleep_enable_gpio_wakeup(); }
    esp_sleep_enable_timer_wakeup(200000);
    ina_write(REG_CONFIG,0x4925);  // shunt only, back-to-back 141 ms averages
    const int64_t start=esp_timer_get_time();
    long long total=0; int samples=0;
    const char* reason="time limit";
    for(;;) {
        esp_light_sleep_start();
        if(esp_sleep_get_wakeup_cause()==ESP_SLEEP_WAKEUP_GPIO) { reason="touch"; break; }
        if(uint16_t raw; ina_read(REG_SHUNT,&raw)==ESP_OK) { total+=static_cast<int16_t>(raw)/2; ++samples; }
        float ax,ay,az,gx,gy,gz;
        if(bmi270_get_acce_data(imu,&ax,&ay,&az)==ESP_OK && bmi270_get_gyro_data(imu,&gx,&gy,&gz)==ESP_OK) {
            const float dx=ax-bx,dy=ay-by,dz=az-bz;
            if(sqrtf(gx*gx+gy*gy+gz*gz)>CONFIG_TAB5_MOTION_DPS || sqrtf(dx*dx+dy*dy+dz*dz)*1000.f>CONFIG_TAB5_MOTION_MILLI_G) { reason="motion"; break; }
            bx+=dx*0.2f; by+=dy*0.2f; bz+=dz*0.2f;  // same ~0.8 s time constant at 5 Hz
        }
        if(const int limit=standby_limit_ms; limit && esp_timer_get_time()-start>=limit*1000LL) break;
    }
    esp_sleep_disable_wakeup_source(ESP_SLEEP_WAKEUP_TIMER);
    if(touch_wake) { esp_sleep_disable_wakeup_source(ESP_SLEEP_WAKEUP_GPIO); gpio_wakeup_disable(BSP_LCD_TOUCH_INT); }
    ina_write(REG_CONFIG,INA226_CONFIG);
    const int mean=samples?static_cast<int>(total/samples):0;
    model.count(-mean,now_ms());  // no battery reads ran meanwhile; on USB the pack reads about 0
    save_charge();
    ESP_LOGI(TAG,"standby: %lld s, woken by %s, mean %d mA",(esp_timer_get_time()-start)/1000000,reason,mean);
    return reason;
}
std::atomic<bool> motion_running{false};
std::atomic<void(*)()> motion_callback{nullptr};
void motion_task(void*) {
    bmi270_driver_config_t driver={};
    driver.addr=BMI270_I2C_ADDRESS_L;
    driver.interface=BMI270_USE_I2C;
    driver.i2c_bus=bsp_i2c_get_handle();
    bmi270_handle_t* imu=nullptr;
    // bmi270_create() soft-resets the chip and then waits pdMS_TO_TICKS(10),
    // which at 100 Hz is one tick: anywhere from ~0 to 10 ms, depending on
    // where the reset lands relative to the tick. Too short, and the next read
    // finds the chip still restarting ("Failed to read the power config").
    // Boot is deterministic, so a given image either always or never hit it.
    // Starting right after a tick makes the wait a full tick; retry anyway.
    esp_err_t result=ESP_ERR_INVALID_STATE;
    for(int attempt=1;driver.i2c_bus && attempt<=3;++attempt) {
        vTaskDelay(1);  // begin at a tick boundary
        if((result=bmi270_create(&driver,&imu))==ESP_OK) break;
        ESP_LOGW(TAG,"BMI270 start attempt %d failed: %s",attempt,esp_err_to_name(result));
        vTaskDelay(pdMS_TO_TICKS(50));
    }
    if(result==ESP_OK) {
        bmi270_config_t config{BMI270_ACC_ODR_50_HZ,BMI270_ACC_RANGE_4_G,BMI270_GYR_ODR_50_HZ,BMI270_GYR_RANGE_500_DPS};
        result=bmi270_start(imu,&config);
    }
    if(result!=ESP_OK) {
        ESP_LOGW(TAG,"BMI270 unavailable: %s; motion wake disabled",esp_err_to_name(result));
        if(imu) bmi270_delete(imu);
        motion_running=false;
        vTaskDelete(nullptr);
        return;
    }
    ESP_LOGI(TAG,"Motion detection started: >%d dps or >%d mg, 25 Hz",CONFIG_TAB5_MOTION_DPS,CONFIG_TAB5_MOTION_MILLI_G);
    float bx=0,by=0,bz=0;
    bool seeded=false;
    unsigned failures=0;
    TickType_t last_trigger=0, wake=xTaskGetTickCount();
#ifdef CONFIG_TAB5_MOTION_LOG
    float max_dps=0, max_mg=0;
    TickType_t log_at=wake+pdMS_TO_TICKS(1000);
#endif
    for(;;) {
        vTaskDelayUntil(&wake,pdMS_TO_TICKS(40));
        if(standby_requested) {
            standby_result=run_standby(imu);
            standby_requested=false;
            xSemaphoreGive(standby_done);
            seeded=false; wake=xTaskGetTickCount();
            if(auto callback=motion_callback.load()) callback();  // wake the screen
            continue;
        }
        if(motion_paused) { seeded=false; continue; }
        float ax,ay,az,gx,gy,gz;
        if(bmi270_get_acce_data(imu,&ax,&ay,&az)!=ESP_OK || bmi270_get_gyro_data(imu,&gx,&gy,&gz)!=ESP_OK) {
            if(++failures==25) ESP_LOGW(TAG,"IMU reads failing on the I2C bus");
            continue;
        }
        failures=0;
        if(!seeded) { bx=ax; by=ay; bz=az; seeded=true; continue; }
        // Slow baseline (~0.8 s time constant): gravity is filtered out while
        // a pickup still counts as motion until the baseline catches up.
        float dx=ax-bx,dy=ay-by,dz=az-bz;
        bx+=dx*0.05f; by+=dy*0.05f; bz+=dz*0.05f;
        float dps=sqrtf(gx*gx+gy*gy+gz*gz);
        float mg=sqrtf(dx*dx+dy*dy+dz*dz)*1000.f;
#ifdef CONFIG_TAB5_MOTION_LOG
        max_dps=std::max(max_dps,dps); max_mg=std::max(max_mg,mg);
        if(TickType_t now=xTaskGetTickCount(); now>=log_at) {
            ESP_LOGI(TAG,"motion max: %.1f dps, %.0f mg",max_dps,max_mg);
            max_dps=max_mg=0; log_at=now+pdMS_TO_TICKS(1000);
        }
#endif
        if(dps>CONFIG_TAB5_MOTION_DPS || mg>CONFIG_TAB5_MOTION_MILLI_G) {
            TickType_t now=xTaskGetTickCount();
            if(now-last_trigger>=pdMS_TO_TICKS(500)) {
                last_trigger=now;
                if(auto callback=motion_callback.load()) callback();
            }
        }
    }
}
}
void motion_start(void (*on_motion)()) {
    motion_callback=on_motion;
    if(!standby_done) standby_done=xSemaphoreCreateBinary();
    bool expected=false;
    if(!motion_running.compare_exchange_strong(expected,true)) return;
    if(xTaskCreate(motion_task,"motion",4096,nullptr,2,nullptr)!=pdPASS) {
        motion_running=false;
        ESP_LOGE(TAG,"Unable to start the motion task");
    }
}
bool motion_active() { return motion_running.load(); }
void motion_pause(bool paused) { motion_paused=paused; }
const char* power_standby(int limit_ms) {
    if(!motion_running || !standby_done) return "unavailable";
    standby_limit_ms=limit_ms;
    standby_requested=true;
    // The motion task gives up after a failed IMU start; do not wait forever.
    if(xSemaphoreTake(standby_done,portMAX_DELAY)!=pdTRUE) return "failed";
    return standby_result;
}
