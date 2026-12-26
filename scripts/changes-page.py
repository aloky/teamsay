#!/usr/bin/env python3
"""Writes site/changes.html from CHANGELOG.md, the same text the releases get.

    python scripts/changes-page.py           write the page
    python scripts/changes-page.py --check   fail if the page is out of date
"""
import datetime
import html
import pathlib
import re
import sys

ROOT = pathlib.Path(__file__).resolve().parent.parent
PAGE = ROOT / "site" / "changes.html"
HOME = ROOT / "site" / "index.html"
RELEASES = "https://github.com/aloky/teamsay/releases"

HEAD = """<!doctype html>
<!-- Made by scripts/changes-page.py from CHANGELOG.md. Change the text there. -->
<html lang="en">
<head>
<meta charset="utf-8">
<meta name="viewport" content="width=device-width, initial-scale=1">
<title>What’s new in TeamSay</title>
<meta name="description" content="What is new, improved and fixed in every version of TeamSay.">
<link rel="canonical" href="https://teamsay.novo.kg/changes">
<meta property="og:type" content="website">
<meta property="og:url" content="https://teamsay.novo.kg/changes">
<meta property="og:title" content="What’s new in TeamSay">
<meta property="og:description" content="What is new, improved and fixed in every version.">
<meta property="og:image" content="https://teamsay.novo.kg/assets/og.png">
<meta name="theme-color" content="#0E0E0E">
<link rel="icon" href="/assets/mark.svg" type="image/svg+xml">
<link rel="preload" href="/assets/figtree-latin.woff2" as="font" type="font/woff2" crossorigin>
<link rel="stylesheet" href="/style.css">
</head>
<body>
<header class="top">
  <div class="wrap bar">
    <a class="brand" href="/" aria-label="TeamSay, home page"><img src="/assets/mark.svg" alt="" width="38" height="38"><span>TeamSay</span></a>
    <div class="bar-buttons">
      <a class="button small ghost github" data-stars aria-label="GitHub" href="https://github.com/aloky/teamsay"><svg class="os" viewBox="0 0 24 24" aria-hidden="true"><path d="M12 .3a12 12 0 0 0-3.8 23.38c.6.12.83-.26.83-.57L9 21.07c-3.34.72-4.04-1.61-4.04-1.61-.55-1.39-1.34-1.76-1.34-1.76-1.08-.74.09-.73.09-.73 1.2.09 1.84 1.24 1.84 1.24 1.07 1.83 2.8 1.3 3.49 1 .1-.78.42-1.31.76-1.61-2.67-.3-5.47-1.33-5.47-5.93 0-1.31.47-2.38 1.24-3.22-.14-.3-.54-1.52.1-3.18 0 0 1-.32 3.3 1.23a11.5 11.5 0 0 1 6 0c2.28-1.55 3.29-1.23 3.29-1.23.64 1.66.24 2.88.12 3.18a4.65 4.65 0 0 1 1.23 3.22c0 4.61-2.8 5.63-5.48 5.92.42.36.81 1.1.81 2.22l-.01 3.29c0 .31.2.69.82.57A12 12 0 0 0 12 .3"/></svg><span class="name">GitHub</span></a>
      <a class="button small" href="/#client">Download</a>
    </div>
  </div>
</header>

<main class="wrap changes">
  <h1>What’s new</h1>
"""

FOOT = f"""</main>

<footer class="wrap">
  <a href="/">TeamSay</a>
  <a href="https://github.com/aloky/teamsay">Source code</a>
  <a href="{RELEASES}">All versions and checksums</a>
  <a href="https://github.com/aloky/teamsay/issues">Report a problem</a>
  <p class="legal">
    © 2026 aloky and TeamSay contributors. Free and open source under the <a href="https://github.com/aloky/teamsay/blob/main/LICENSE-MIT">MIT</a> or <a href="https://github.com/aloky/teamsay/blob/main/LICENSE-APACHE">Apache 2.0</a> license.<br>
    Made with <span class="heart" role="img" aria-label="love">♥</span> by <a href="https://novo.kg">novo.kg</a>
  </p>
</footer>
<script src="/stars.js" defer></script>
</body>
</html>
"""


def inline(text):
    """The little Markdown the changelog uses: code, bold and links."""
    out = []
    for i, part in enumerate(re.split(r"`([^`]+)`", text)):
        part = html.escape(part)
        if i % 2:
            out.append(f"<code>{part}</code>")
            continue
        part = re.sub(r"\*\*(.+?)\*\*", r"<strong>\1</strong>", part)
        out.append(re.sub(r"\[([^\]]+)\]\((https://[^)\s]+)\)", r'<a href="\2">\1</a>', part))
    return "".join(out)


def page(changelog):
    out, in_list, in_version = [], False, False

    def end_list():
        nonlocal in_list
        if in_list:
            out.append("      </ul>")
        in_list = False

    def end_version():
        end_list()
        if in_version:
            out.append("    </div>\n  </article>")

    for number, line in enumerate(changelog.splitlines(), 1):
        line = line.rstrip()
        if line.startswith("## "):
            match = re.fullmatch(r"## (\d+\.\d+\.\d+) - (\d{4}-\d\d-\d\d)", line)
            if not match:
                sys.exit(f"CHANGELOG.md:{number}: expected '## 1.2.3 - 2026-01-31', found '{line}'")
            end_version()
            version, day = match.groups()
            date = datetime.date.fromisoformat(day)
            latest = "" if in_version else "<em>Latest</em>"
            in_version = True
            out.append(f"""  <article id="v{version}">
    <header>
      <h2>{version}{latest}</h2>
      <time datetime="{day}">{date:%B} {date.day}, {date.year}</time>
      <a href="{RELEASES}/tag/v{version}">Files on GitHub</a>
    </header>
    <div>""")
        elif not in_version or not line:
            continue
        elif line.startswith("### "):
            end_list()
            out.append(f"      <h3>{inline(line[4:])}</h3>")
        elif line.startswith("- "):
            if not in_list:
                out.append("      <ul>")
            in_list = True
            out.append(f"        <li>{inline(line[2:])}</li>")
        elif line[0].isspace() or line[0] in "#*>|":
            sys.exit(f"CHANGELOG.md:{number}: the page cannot show this line: '{line}'")
        else:
            end_list()
            out.append(f"      <p>{inline(line)}</p>")
    end_version()
    if not in_version:
        sys.exit("CHANGELOG.md has no versions")
    return HEAD + "\n".join(out) + "\n" + FOOT


def home(text, changelog):
    """The home page with the newest version of the changelog in it."""
    newest = re.search(r"^## (\d+\.\d+\.\d+) ", changelog, re.M)[1]
    text, found = re.subn(r"Early version [\d.]*\d", f"Early version {newest}", text)
    if found != 1:
        sys.exit("site/index.html: expected 'Early version 1.2.3' once")
    return text


def main():
    changelog = (ROOT / "CHANGELOG.md").read_text(encoding="utf-8")
    made = page(changelog)
    index = HOME.read_text(encoding="utf-8")
    new_index = home(index, changelog)
    if sys.argv[1:] == ["--check"]:
        if not PAGE.exists() or PAGE.read_text(encoding="utf-8") != made:
            sys.exit("site/changes.html is out of date: run python scripts/changes-page.py")
        if index != new_index:
            sys.exit("site/index.html names an old version: run python scripts/changes-page.py")
    elif sys.argv[1:]:
        sys.exit(__doc__)
    else:
        PAGE.write_text(made, encoding="utf-8", newline="\n")
        HOME.write_text(new_index, encoding="utf-8", newline="\n")


main()
