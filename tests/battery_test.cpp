// Battery model tests. Readings come from this device's logs (October 2026).
#include "battery_model.hpp"
#include <cstdio>
#include <cstdlib>
#include <string>

namespace {
int checks = 0;
void expect(bool condition, const std::string& message) {
    ++checks;
    if (!condition) { std::fprintf(stderr, "FAIL: %s\n", message.c_str()); std::exit(1); }
}
BatteryReading at(int mv, int ma) { return {mv, ma}; }

// A model fed readings 10 s apart, as main.cpp does.
struct Feed {
    BatteryModel m;
    int64_t now = 0;
    void read(int mv, int ma) { m.update(at(mv, ma), now); now += 10000; }
    void hold(int mv, int ma, int minutes) { for (int i = 0; i < minutes * 6; ++i) read(mv, ma); }
    int percent() const { return m.percent(); }
};

void curve() {
    expect(BatteryModel::percent_for_cell_mv(3000) == 0 && BatteryModel::percent_for_cell_mv(3300) == 0, "empty end");
    expect(BatteryModel::percent_for_cell_mv(4150) == 100 && BatteryModel::percent_for_cell_mv(4300) == 100, "full end");
    expect(BatteryModel::percent_for_cell_mv(8193 / 2) >= 99, "the pack eleven hours off the charger is full");
    expect(BatteryModel::percent_for_cell_mv(3700) < 30, "3.70 V is low, not the straight line's 47%");
    expect(BatteryModel::percent_for_cell_mv(4025) == 83, "interpolates between points");
    int last = -1;
    for (int mv = 3200; mv <= 4250; mv += 5) {
        const int p = BatteryModel::percent_for_cell_mv(mv);
        expect(p >= last, "curve is monotonic at " + std::to_string(mv) + " mV");
        last = p;
    }
}

void load_correction() {
    // The same pack 40 s apart: on battery, then on the charger.
    const int on_battery = BatteryModel::resting_cell_mv(at(8058, -231));
    const int charging = BatteryModel::resting_cell_mv(at(8290, 1006));
    expect(std::abs(on_battery - charging) <= 5, "load correction makes both readings agree");
    // The old formula showed this charging reading as 100%.
    BatteryModel m;
    m.update(at(8331, 1005), 0);
    expect(m.percent() >= 85 && m.percent() <= 95, "1 A charge at 8331 mV is about 90%, got " + std::to_string(m.percent()));
}

void sources() {
    expect(BatteryModel::source_for(at(8300, 171)) == PowerSource::Charging, "charging");
    expect(BatteryModel::source_for(at(8058, -231)) == PowerSource::Battery, "discharging");
    expect(BatteryModel::source_for(at(8292, -1)) == PowerSource::External, "about 0 mA on USB is external power");
}

void charge_then_full() {
    Feed f;
    // Constant-voltage end of a charge: high voltage, tapering current.
    for (int ma : {246, 216, 193, 171}) {
        f.read(8377, ma);
        expect(f.percent() == 99, "still charging, so not 100% yet");
        expect(f.m.source() == PowerSource::Charging, "charging while current flows");
    }
    f.read(8322, -1);  // the charger stopped
    expect(f.percent() == 100 && f.m.source() == PowerSource::External, "charge done reads 100% on external power");
    f.hold(8292, -1, 30);  // relaxing
    expect(f.percent() == 100, "stays full while relaxing on USB");
}

void unplugging_full_stays_full() {
    // Off the charger the loaded pack sags (surface charge); voltage alone
    // slid the gauge from 100% to 98% and on down within minutes.
    Feed f;
    f.read(8338, -2);
    f.hold(8273, -1, 10);
    expect(f.percent() == 100, "full on USB");
    f.read(8210, -228);  // logged, unplugged
    expect(f.percent() == 100, "unplugging a full pack keeps 100%, got " + std::to_string(f.percent()));
    f.hold(8150, -240, 10);
    // 240 mA for 10 minutes is 40 mAh, 2% of 2000 mAh.
    expect(f.percent() >= 97 && f.percent() <= 99, "ten minutes at 240 mA use about 2%, got " + std::to_string(f.percent()));
}

void relaxing_on_usb_stays_full() {
    // Logged: the charger stopped at 8338 mV, then the pack relaxed on USB
    // with 0 mA for eleven hours. Crossing 4.10 V/cell, the old gauge fell
    // to 93% while still plugged in, and unplugging (230 mA) kept 93%.
    Feed f;
    f.read(8376, 178);
    f.read(8338, -2);
    expect(f.percent() == 100, "charge done");
    for (int mv = 8338; mv >= 8193; --mv) f.hold(mv, -1, 4);  // about 10 hours
    expect(f.percent() == 100, "relaxing on USB does not lose charge, got " + std::to_string(f.percent()));
    f.read(8138, -230);  // unplugged
    expect(f.percent() == 100, "unplugging after the long rest keeps 100%, got " + std::to_string(f.percent()));
}

void counts_the_charge_used() {
    Feed f;
    f.hold(8292, -1, 1);
    f.hold(8110, -200, 60);  // 200 mAh: 10%
    expect(f.percent() == 90, "an hour at 200 mA is 10% of 2000 mAh, got " + std::to_string(f.percent()));
    f.m.count(-54, f.now + 3 * 3600000LL);  // standby, 162 mAh
    f.now += 3 * 3600000LL;
    f.read(7980, -80);
    expect(f.percent() >= 81 && f.percent() <= 83, "three hours of standby at 54 mA is about 8%, got " + std::to_string(f.percent()));
}

void discharge_never_rises() {
    Feed f;
    f.hold(7700, -150, 2);  // seeded from voltage
    const int start = f.percent();
    int shown = start;
    // Noisy readings as the backlight and Wi-Fi change the load.
    const int noise[][2] = {{7690, -240}, {7720, -90}, {7680, -250}, {7710, -110}, {7670, -230}, {7700, -100}};
    for (int round = 0; round < 5; ++round)
        for (auto& n : noise) {
            f.read(n[0], n[1]);
            expect(f.percent() <= shown, "percent rose on battery: " + std::to_string(shown) + " -> " + std::to_string(f.percent()));
            shown = f.percent();
        }
    expect(start - shown <= 2, "five minutes of noise does not drain the gauge, lost " + std::to_string(start - shown));
}

void voltage_reins_in_the_count() {
    // Counting from 100% while the voltage says much less, as a wrong capacity would.
    Feed f;
    f.hold(8292, -1, 1);
    f.hold(8012, -40, 60);  // about 82% by voltage; counting alone would show 98%
    expect(f.m.voltage_percent() >= 80 && f.m.voltage_percent() <= 84, "voltage reads about 82%");
    expect(f.percent() <= 93, "the count is pulled to within about 10 points, got " + std::to_string(f.percent()));
}

void restored_after_restart() {
    BatteryModel m;
    m.restore(73.4);
    m.update(at(7760, -200), 0);  // voltage alone: about 50%
    expect(m.percent() == 73, "a restart resumes the counted percent, got " + std::to_string(m.percent()));
}

void absent_and_swap() {
    Feed f;
    f.read(4200, 0);
    expect(!f.m.known(), "no pack below 5 V");
    f.hold(7300, -200, 2);
    const int low = f.percent();
    f.hold(8250, -200, 1);  // a charged pack swapped in on USB
    expect(f.percent() - low >= 40, "a pack swap is believed within a minute, got " + std::to_string(low) + " -> " + std::to_string(f.percent()));
}
}

int main() {
    curve();
    load_correction();
    sources();
    charge_then_full();
    unplugging_full_stays_full();
    relaxing_on_usb_stays_full();
    counts_the_charge_used();
    discharge_never_rises();
    voltage_reins_in_the_count();
    restored_after_restart();
    absent_and_swap();
    std::printf("battery tests passed (%d checks)\n", checks);
    return 0;
}
