"""Generate the capability test's 0.6-second, 48 kHz synthetic chime."""

import math
import struct
import sys
import wave
from pathlib import Path


def main():
    example = (
        Path(sys.argv[1])
        if len(sys.argv) > 1
        else Path(__file__).resolve().parents[1] / "examples/switch_captest"
    )
    rate = 48000
    frames = rate * 3 // 5
    samples = b"".join(
        struct.pack("<h", round(8192 * (1 - i / frames) * math.sin(2 * math.pi * 880 * i / rate)))
        for i in range(frames)
    )
    for assets in [example / "assets", example / "romfs/assets"]:
        assets.mkdir(parents=True, exist_ok=True)
        with wave.open(str(assets / "captest.wav"), "wb") as audio:
            audio.setparams((1, 2, rate, frames, "NONE", "not compressed"))
            audio.writeframes(samples)


if __name__ == "__main__":
    main()
