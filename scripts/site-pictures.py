#!/usr/bin/env python3
"""Draws the pictures of the app for the site, the README and the preview of links.

    uv run --with pillow python scripts/site-pictures.py

A test of the client draws the screens. Chrome puts the preview together; its path can be given
in the environment variable CHROME.
"""
import os
import pathlib
import shutil
import subprocess
import sys
import tempfile

from PIL import Image, ImageDraw

ROOT = pathlib.Path(__file__).resolve().parent.parent
ASSETS = ROOT / "site" / "assets"
SIZE = (720, 1280)
CHROMES = [
    os.environ.get("CHROME"),
    shutil.which("google-chrome"),
    shutil.which("chromium"),
    r"C:\Program Files\Google\Chrome\Application\chrome.exe",
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
]

PREVIEW = """<meta charset="utf-8"><link rel="stylesheet" href="{root}/site/style.css"><style>
body{{width:1200px;height:630px;overflow:hidden;color:#0e0e0e;background:radial-gradient(60% 80% at 45% 0,#ffa640,transparent),linear-gradient(100deg,#ff6a00,#f55200)}}
main{{padding:48px 64px}}
p{{display:flex;align-items:center;gap:16px;font-size:40px;font-weight:700}}p img{{width:84px}}
h1{{font-size:76px;margin:70px 0 0;text-align:left;width:540px}}
.ph{{position:absolute;right:56px;top:44px;display:flex;gap:22px}}
.ph img{{width:252px;border-radius:16px;box-shadow:0 0 0 7px #0e0e0e2e}}.ph img+img{{margin-top:44px}}
</style><main><p><img src="{root}/assets/logo/mark.svg" alt="">TeamSay</p>
<h1>Voice chat that runs on your server</h1>
<div class="ph"><img src="{root}/site/assets/chat.png" alt=""><img src="{root}/site/assets/rooms.png" alt=""></div></main>
"""


CHART = """<meta charset="utf-8"><link rel="stylesheet" href="{root}/site/style.css"><style>
body{{width:1000px;background:none}}.bench{{width:1000px;max-width:none;padding:48px 40px 34px}}
h2{{font-size:42px;text-align:center;margin:0 0 14px}}.sub{{text-align:center;margin:0 auto 34px!important;font-size:18px}}
.foot{{display:flex;justify-content:space-between;margin:0!important}}
</style><div class="bench"><h2>Leaves the memory to your game</h2>
<p class="sub">Memory in use on Windows, connected, nobody talking. Less is better.</p>
{table}<p class="foot"><span><strong>Preliminary:</strong> a few short measurements on one computer</span><span>December 2026</span></p></div>
"""


def rounded(path):
    """The window has round corners, the drawn picture has not."""
    big = Image.new("L", (SIZE[0] * 4, SIZE[1] * 4), 0)
    box = (0, 0, big.width - 1, big.height - 1)
    ImageDraw.Draw(big).rounded_rectangle(box, 4 * 36, fill=255)
    picture = Image.open(path).convert("RGBA")
    picture.putalpha(big.resize(SIZE, Image.Resampling.LANCZOS))
    return picture


def save(picture, name):
    small = picture.quantize(256, method=Image.Quantize.FASTOCTREE, dither=Image.Dither.NONE)
    small.save(ASSETS / f"{name}.png", optimize=True)


def main():
    chrome = next((c for c in CHROMES if c and pathlib.Path(c).exists()), None)
    if not chrome:
        sys.exit("Chrome was not found: set CHROME to its path")
    with tempfile.TemporaryDirectory(ignore_cleanup_errors=True) as folder:
        test = ["cargo", "test", "--locked", "-p", "teamsay-desktop", "pictures_of_the_site"]
        env = os.environ | {"TEAMSAY_PICTURES": folder}
        subprocess.run([*test, "--", "--ignored"], cwd=ROOT, env=env, check=True)
        folder = pathlib.Path(folder)
        save(rounded(folder / "lobbies.ppm"), "lobbies")
        names = ["chat", "rooms", "avatar"]
        screens = [rounded(folder / f"{name}.ppm") for name in names]
        for name, screen in zip(names, screens):
            save(screen, name)

        gap = 60
        width = 3 * SIZE[0] + 2 * gap
        row = Image.new("RGBA", (width, SIZE[1]), (0, 0, 0, 0))
        for i, screen in enumerate(screens):
            row.paste(screen, (i * (SIZE[0] + gap), 0))
        size = (1500, 1500 * SIZE[1] // width)
        save(row.resize(size, Image.Resampling.LANCZOS), "app")

        site = (ROOT / "site" / "index.html").read_text(encoding="utf-8")
        table = site[site.index("<table>") : site.index("</table>")] + "</table>"
        table = table.replace('src="assets/', f'src="{ROOT.as_uri()}/site/assets/')
        page = folder / "chart.html"
        page.write_text(CHART.format(root=ROOT.as_uri(), table=table), encoding="utf-8")
        shot = folder / "memory.png"
        options = ["--headless=new", "--disable-gpu", "--hide-scrollbars", "--window-size=1000,900"]
        options += ["--force-device-scale-factor=2", "--default-background-color=00000000"]
        options += ["--allow-file-access-from-files", f"--user-data-dir={folder / 'chrome'}"]
        command = [chrome, *options, f"--screenshot={shot}", page.as_uri()]
        subprocess.run(command, check=True, timeout=60, capture_output=True)
        chart = Image.open(shot).convert("RGBA")
        chart.crop(chart.getbbox()).save(ASSETS / "memory.png", optimize=True)

        page = folder / "preview.html"
        page.write_text(PREVIEW.format(root=ROOT.as_uri()), encoding="utf-8")
        shot = folder / "og.png"
        options = ["--headless=new", "--disable-gpu", "--hide-scrollbars", "--window-size=1200,630"]
        options += ["--allow-file-access-from-files", f"--user-data-dir={folder / 'chrome'}"]
        command = [chrome, *options, f"--screenshot={shot}", page.as_uri()]
        subprocess.run(command, check=True, timeout=60, capture_output=True)
        Image.open(shot).convert("RGB").save(ASSETS / "og.png", optimize=True)


main()
