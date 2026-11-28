# SPDX-License-Identifier: MIT
def write(watts):
    with open("/sys/class/powercap/intel-rapl:0/constraint_0_power_limit_uw", "w") as f:
        f.write(str(watts * 1000000))
