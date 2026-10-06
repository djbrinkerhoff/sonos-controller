#include "battery_model.hpp"
#include <algorithm>
#include <cmath>
#include <cstdlib>
#include <iterator>

namespace {
struct Point { int cell_mv, percent; };
// Resting voltage of one Li-ion cell against charge, ascending.
constexpr Point CURVE[] = {
    {3300, 0},  {3500, 3},  {3600, 7},  {3650, 12}, {3690, 18}, {3720, 25},
    {3750, 32}, {3780, 40}, {3810, 48}, {3850, 56}, {3900, 65}, {3950, 73},
    {4000, 80}, {4050, 87}, {4095, 100},
};
constexpr int SEED_READINGS = 6;  // readings (10 s apart) averaged into a start from voltage
constexpr int BAND = 10;          // count and voltage may disagree this far before voltage pulls
constexpr double PULL = 0.02;     // share of the excess corrected per reading: about 8 minutes
constexpr int SWAP = 25;          // this far apart for SWAP_READINGS readings: a different pack
constexpr int SWAP_READINGS = 3;
}

int BatteryModel::percent_for_cell_mv(int cell_mv) {
    if (cell_mv <= CURVE[0].cell_mv) return 0;
    if (cell_mv >= std::rbegin(CURVE)->cell_mv) return 100;
    auto hi = std::find_if(std::begin(CURVE), std::end(CURVE), [&](const Point& p) { return p.cell_mv >= cell_mv; });
    auto lo = std::prev(hi);
    return lo->percent + (cell_mv - lo->cell_mv) * (hi->percent - lo->percent) / (hi->cell_mv - lo->cell_mv);
}

int BatteryModel::resting_cell_mv(const BatteryReading& r) {
    // Charging pushes the terminal voltage up by I*R, discharging pulls it down.
    return (r.pack_mv - r.current_ma * INTERNAL_MOHM / 1000) / 2;
}

PowerSource BatteryModel::source_for(const BatteryReading& r) {
    if (r.current_ma > CURRENT_DEADBAND_MA) return PowerSource::Charging;
    if (r.current_ma < -CURRENT_DEADBAND_MA) return PowerSource::Battery;
    return PowerSource::External;
}

void BatteryModel::count(int mean_current_ma, int64_t now_ms) {
    if (charge_ >= 0 && last_ms_ >= 0 && now_ms > last_ms_) {
        const double mah = mean_current_ma * (now_ms - last_ms_) / 3600000.0;
        charge_ = std::clamp(charge_ + mah * 100 / CAPACITY_MAH, 0.0, 100.0);
    }
    last_ms_ = now_ms;
}

void BatteryModel::restore(double percent) {
    charge_ = std::clamp(percent, 0.0, 100.0);
    seeds_ = SEED_READINGS;
    far_ = 0;
}

bool BatteryModel::update(const BatteryReading& r, int64_t now_ms) {
    if (r.pack_mv < MIN_PACK_MV) { *this = BatteryModel(); return false; }
    source_ = source_for(r);
    voltage_ = percent_for_cell_mv(resting_cell_mv(r));
    count(r.current_ma, now_ms);  // the snapshot stands for the whole span since the last reading
    bool restart = shown_ < 0;
    if (source_ == PowerSource::External && resting_cell_mv(r) >= FULL_CELL_MV) {
        // The charger stopped at a full voltage: the anchor everything counts from.
        charge_ = 100;
        seeds_ = SEED_READINGS;
        far_ = 0;
    } else if (charge_ < 0 || seeds_ < SEED_READINGS) {
        // No anchor: average the first readings' voltage (counting meanwhile).
        charge_ = charge_ < 0 ? voltage_ : charge_ + (voltage_ - charge_) / (seeds_ + 1);
        ++seeds_;
        restart = true;
    } else {
        const double gap = voltage_ - charge_;
        far_ = std::abs(gap) > SWAP ? far_ + 1 : 0;
        if (far_ >= SWAP_READINGS) {
            charge_ = voltage_;  // a different pack
            far_ = 0;
            restart = true;
        } else if (std::abs(gap) > BAND) {
            charge_ += PULL * (gap - std::copysign(BAND, gap));
        }
    }
    const int target = static_cast<int>(std::lround(charge_));
    if (restart) shown_ = target;
    else if (source_ == PowerSource::Battery) shown_ = std::min(shown_, target);  // never creeps up on battery
    else if (source_ == PowerSource::Charging) shown_ = std::max(shown_, target);  // never creeps down while charging
    else shown_ = target;
    // Still taking current means not yet full; the charger stopping is what 100% means.
    if (source_ == PowerSource::Charging) shown_ = std::min(shown_, 99);
    shown_ = std::clamp(shown_, 0, 100);
    return true;
}
