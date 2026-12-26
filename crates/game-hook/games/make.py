"""Makes games.tsv from a readable copy of Medal's game list: python make.py MedalGameInfo.db

One game per line, with tabs between: name, programs, "w" if Medal records it without its hook, window
classes, parts of titles. Classes and titles are only given where the program alone does not say which
game it is. Several values are separated by ¦. The order is Medal's, where well-known games come first."""

import re
import sqlite3
import sys
from collections import Counter
from pathlib import Path

RUNTIMES = {"java", "javaw", "python", "pythonw", "dotnet", "node", "nw", "electron"}
# Names that a program outside of the list could easily have too.
COMMON = RUNTIMES | set("app client config demo engine game games launcher main play player project release run setup start test win windows".split())
JAVA_CLASSES = {"GLFW30", "LWJGL"}
CLIENTS = ["lunar client", "badlion", "feather client", "labymod", "solar engine", "solar tweaks", "salwyrr"]

db = sqlite3.connect(f"file:{Path(sys.argv[1]).as_posix()}?mode=ro", uri=True)


def values(table, column, game):
    """In their order, without repetitions and leftovers such as line breaks."""
    found = [" ".join(v.split()) for (v,) in db.execute(f"select {column} from {table} where GameID = ?", (game,)) if v]
    return list(dict.fromkeys(v for v in found if v))


def programs(game):
    names = [re.sub(r"\.exe$", "", f.split("\\")[-1], flags=re.I).strip() for f in values("GameFiles", "FileName", game)]
    # Windows itself owns the windows of Store apps, so they cannot be told apart by program.
    return list({n.lower(): n for n in names if n and n.lower() != "applicationframehost"}.values())


def shorten(name, titles):
    """Titles often carry versions or names of players. The game's own name is enough if it is in there."""
    base = re.sub(r"\(.*?\)", "", name).strip()
    if base and any(base in t for t in titles):
        return [base]
    titles = [t for t in titles if not any(c in t.lower() for c in CLIENTS)]
    return [t for t in titles if not any(o != t and o in t for o in titles)]


rows = []
for game, name, no_hook in db.execute("select GameID, DisplayName, WindowCapture from GameInfo where Enabled = 1 order by GameID"):
    if found := programs(game):
        rows.append((" ".join(name.split()), found, no_hook, values("WindowClasses", "WindowClass", game), values("WindowCaptions", "WindowCaption", game)))

shared = Counter(p.lower() for row in rows for p in row[1])
pairs = Counter((p.lower(), c) for row in rows for p in row[1] for c in row[3])
lines, left_out = [], 0
for name, found, no_hook, classes, titles in rows:
    lower = {p.lower() for p in found}
    if lower & {"java", "javaw"}:
        # Java games are always recognised by their title. The class only has to be one that can draw.
        usable = not classes or JAVA_CLASSES & set(classes)
        classes, titles = [], shorten(name, titles)
        complete = usable and titles
    elif lower & COMMON or any(shared[p] > 1 for p in lower):
        needs_title = lower & RUNTIMES or not classes or any(pairs[p, c] > 1 for p in lower for c in classes)
        titles = shorten(name, titles) if needs_title else []
        complete = (titles or not lower & RUNTIMES) and (classes or titles)
    else:
        classes, titles, complete = [], [], True
    if not complete:
        left_out += 1
        continue
    lines.append("\t".join([name, "¦".join(found), "w" if no_hook else "", "¦".join(classes), "¦".join(titles)]).rstrip("\t"))

Path(__file__).with_name("games.tsv").write_text("\n".join(lines) + "\n", encoding="utf-8", newline="\n")
print(f"{len(lines)} games, {left_out} too vague, {sum(1 for l in lines if l.split(chr(9))[2:3] == ['w'])} that Medal records without its hook")
