"""The capability test's synthetic audio is generated, never committed."""

import array
import subprocess
import sys
import tempfile
import unittest
import wave
from pathlib import Path

ROOT = Path(__file__).resolve().parents[3]
GENERATOR = ROOT / "switch/bevy-horizon/scripts/generate_captest_audio.py"


class CaptestAudio(unittest.TestCase):
    def test_generated_audio_serves_both_sd_assets_and_romfs(self):
        with tempfile.TemporaryDirectory() as directory:
            example = Path(directory)
            command = [sys.executable, str(GENERATOR), str(example)]
            subprocess.run(command, check=True)
            sd = example / "assets/captest.wav"
            romfs = example / "romfs/assets/captest.wav"
            original = sd.read_bytes()
            self.assertEqual(original, romfs.read_bytes())
            with wave.open(str(sd), "rb") as audio:
                self.assertEqual(audio.getparams()[:4], (1, 2, 48000, 28800))
                samples = array.array("h", audio.readframes(audio.getnframes()))
                self.assertGreater(max(samples), 0)
                self.assertLess(min(samples), 0)
            subprocess.run(command, check=True)
            self.assertEqual(sd.read_bytes(), original)


if __name__ == "__main__":
    unittest.main()
