`gan16ui_gen4.json` is a recorded Bluetooth session from a real GAN 16 UI, taken
from the MIT-licensed [smartcube-web-bluetooth](https://github.com/poliva/smartcube-web-bluetooth)
project (`captures/fixture_GAN16ui_FF89_gan-gen4_2026-10-19T17-09-34.json`).

`traffic` holds the raw encrypted packets; `events` holds what that library
decoded from them, which the replay test uses as the expected result.
