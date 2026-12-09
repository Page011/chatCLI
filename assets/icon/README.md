The chatcli logo (`logo.svg` for dark backgrounds, `logo-dark-text.svg` for light) and app icon (`chatcli.ico`, 16 to 256 px; `icon-full*` and `icon-bars.svg` are the two drawings it holds). The Windows exes embed `chatcli.ico`.
Every file has a transparent background. The icon's `>_` is grey, not white, because Windows shows the icon on light and dark backgrounds alike.
Regenerate every file here with `python make_icon.py` (Python 3 with Pillow; `--preview <file.png>` also draws each size on light and dark); edit the shapes in that script, never the output.
