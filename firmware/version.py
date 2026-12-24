# The firmware carries the version of the application it is released with.
import os
import re

Import("env")  # noqa: F821  (provided by PlatformIO)

with open("../Cargo.toml", encoding="utf-8") as file:
    version = re.search(r'^version = "([^"]+)"', file.read(), re.M).group(1)
env.Append(CPPDEFINES=[("FIRMWARE_VERSION", env.StringifyMacro(version))])  # noqa: F821

# Messages of the libraries name their source files. Do not publish where
# those are on this computer.
env.Append(CCFLAGS=["-fmacro-prefix-map=" + os.path.expanduser("~") + "=~"])  # noqa: F821
