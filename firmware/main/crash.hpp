#pragma once
// Survives a panic: the next boot logs where the previous run crashed.
void crash_report();  // call early in app_main, after logging is set up
#include <string>
// The last recorded panic, reported or not (for /crash): an OTA restart keeps
// it even when the boot that logged it is gone.
std::string crash_last();
