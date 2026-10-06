#pragma once
// Battery state of charge from the INA226's pack voltage and current. Plain
// C++ (no ESP-IDF) so it is tested natively (tests/battery_test.cpp).
//
// The charge is counted: the measured current, integrated over time, moves the
// percent from an anchor (the charger stopping = 100%). Voltage alone misled
// near full: off the charger a pack rests high on surface charge, and the
// first minutes of load pull it down, so unplugging a full pack read 91%.
// Voltage still matters where nothing better is known:
// - Seed: with no anchor (a cold boot), the first readings' voltage sets it.
// - Load: the pack's internal resistance shifts the voltage by I*R (about
//   0.19 ohm, measured on this pack: 8058 mV at 231 mA discharge and
//   8290 mV at 1006 mA charge, 40 s apart).
// - Shape: a Li-ion cell's voltage is flat through the middle and drops off
//   at the end, so a resting-voltage curve maps it to a percent.
// - Drift: when the count and the voltage disagree by more than a band (a
//   wrong capacity, a poor seed), the voltage slowly pulls the count back.
#include <cstdint>

enum class PowerSource { Battery, Charging, External };  // External: on USB, not charging (full)

struct BatteryReading {
    int pack_mv = 0;
    int current_ma = 0;  // positive while charging
};

class BatteryModel {
public:
    static constexpr int CAPACITY_MAH = 2000;       // NP-F550-size 2S pack shipped with the Tab5
    static constexpr int INTERNAL_MOHM = 190;
    static constexpr int CURRENT_DEADBAND_MA = 20;  // on battery the device always draws more
    static constexpr int MIN_PACK_MV = 5000;        // below a 2-cell pack's floor: no pack
    static constexpr int FULL_CELL_MV = 4100;       // at or above this with the charger idle: full
    // Resting per-cell voltage -> percent. 100% is where this pack settles
    // on USB with the charger idle: 4.17 V when the charger stops, 4.10 V
    // eleven hours later (8338 -> 8193 mV, logged), still falling about
    // 1 mV in 5 minutes. Generic Li-ion shape between the measured ends; a
    // full logged discharge would refine it.
    static int percent_for_cell_mv(int cell_mv);
    static int resting_cell_mv(const BatteryReading& r);
    static PowerSource source_for(const BatteryReading& r);

    // Feeds one reading taken at now_ms (a monotonic clock that runs through
    // sleep); returns false if no pack is present.
    bool update(const BatteryReading& r, int64_t now_ms);
    // Counts a known mean current from the last reading up to now_ms, for
    // spans without readings (standby measures its own mean).
    void count(int mean_current_ma, int64_t now_ms);
    // Resumes from a percent kept across a restart, instead of seeding from voltage.
    void restore(double percent);

    int percent() const { return shown_; }
    double charge() const { return charge_; }       // counted percent, unrounded; -1 unknown
    int voltage_percent() const { return voltage_; }  // the latest reading's voltage alone
    PowerSource source() const { return source_; }
    bool known() const { return shown_ >= 0; }

private:
    double charge_ = -1;
    int64_t last_ms_ = -1;
    int seeds_ = 0;       // voltage readings averaged into an unanchored start
    int far_ = 0;         // consecutive readings far from the count: a swapped pack
    int voltage_ = -1;
    int shown_ = -1;
    PowerSource source_ = PowerSource::Battery;
};
