#!/usr/bin/env python3
"""Build demo buckets repositories for trying the desktop app.

Needs the `buckets` CLI on PATH (or BUCKETS_CLI) and Pillow for the textures.

    python3 make_demo_repo.py /tmp/demo                 # canalgame, uses `buckets setup`
    python3 make_demo_repo.py /tmp/demo --flat          # narrowboat: no buckets in buckets
    python3 make_demo_repo.py /tmp/demo --db-host /run/postgresql --db-name buckets_demo --db-user me

canalgame shows the expectation map with overlapping buckets: buckets that
hold buckets (texturing, modelling, Island Market, Lock 12, Act 1), one bucket
in several holders at once (brick is in texturing, Island Market and Lock 12),
a holder inside a holder (Act 1 holds Island Market and Lock 12), and
expectations in every state (asked, in progress, delivered, met, blocked),
with enough files to fill the Files zoom level.

narrowboat is the same kind of pipeline with no buckets in buckets, so the
app shows the flat map.
"""
import argparse
import math
import os
import random
import subprocess
import sys
from pathlib import Path

from PIL import Image, ImageDraw, ImageFilter

CLI = os.environ.get("BUCKETS_CLI", "buckets")
ENV = dict(os.environ, BUCKETS_NO_EMBEDDINGS="1")


def run(cwd, *args, user=None):
    env = dict(ENV, BUCKETS_USER=user) if user else ENV
    out = subprocess.run([CLI, *args], cwd=cwd, env=env, capture_output=True, text=True)
    if out.returncode != 0:
        sys.exit(f"buckets {' '.join(args)} failed:\n{out.stderr}{out.stdout}")
    return out.stdout


def expect(repo, text, into, frm=None, user="sam"):
    args = ["expect", text, "--in-bucket", into, "--no-similarity", "--json"]
    if frm:
        args += ["--from", frm]
    import json
    return json.loads(run(repo, *args, user=user))["expectation"]


def step(repo, eid, action, *extra, user=None):
    run(repo, "expectation", action, eid, *extra, user=user)


# ---------------------------------------------------------------- images

def save(img, path):
    path.parent.mkdir(parents=True, exist_ok=True)
    img.save(path)


def brick(path, hue_shift=0, seed=1, size=512, mortar=6, moss=0.0):
    rnd = random.Random(seed)
    img = Image.new("RGB", (size, size), (150, 140, 128))
    d = ImageDraw.Draw(img)
    bw, bh = size // 4, size // 8
    for row in range(8):
        off = (bw // 2) * (row % 2)
        for col in range(-1, 5):
            x0, y0 = col * bw + off, row * bh
            r = 150 + rnd.randint(-25, 25) + hue_shift
            g = 62 + rnd.randint(-12, 12) + int(moss * 60)
            b = 48 + rnd.randint(-10, 10)
            d.rectangle([x0 + mortar // 2, y0 + mortar // 2, x0 + bw - mortar // 2, y0 + bh - mortar // 2], fill=(r, g, b))
    img = img.filter(ImageFilter.GaussianBlur(0.8))
    px = img.load()
    for _ in range(size * 40):
        x, y = rnd.randrange(size), rnd.randrange(size)
        r, g, b = px[x, y]
        n = rnd.randint(-18, 18)
        px[x, y] = (max(0, min(255, r + n)), max(0, min(255, g + n)), max(0, min(255, b + n)))
    save(img, path)


def normal(path, size=256, fx=8, fy=16, strength=1.0):
    img = Image.new("RGB", (size, size))
    px = img.load()
    for y in range(size):
        for x in range(size):
            nx = math.sin(x / size * math.pi * fx) * 0.3 * strength
            ny = math.sin(y / size * math.pi * fy) * 0.3 * strength
            px[x, y] = (int((nx * 0.5 + 0.5) * 255), int((ny * 0.5 + 0.5) * 255), 230)
    save(img, path)


def leaves(path, seed, base=(46, 92, 40), size=256):
    rnd = random.Random(seed)
    img = Image.new("RGBA", (size, size), (0, 0, 0, 0))
    d = ImageDraw.Draw(img)
    for _ in range(70):
        x, y = rnd.randrange(size), rnd.randrange(size)
        r = rnd.randint(8, 22)
        c = tuple(max(0, min(255, v + rnd.randint(-25, 25))) for v in base) + (255,)
        d.ellipse([x - r, y - r // 2, x + r, y + r // 2], fill=c)
    save(img, path)


def flat(path, colour, seed, size=256, noise=24):
    rnd = random.Random(seed)
    img = Image.new("RGB", (size, size), colour)
    px = img.load()
    for _ in range(size * 30):
        x, y = rnd.randrange(size), rnd.randrange(size)
        n = rnd.randint(-noise, noise)
        px[x, y] = tuple(max(0, min(255, v + n)) for v in colour)
    save(img.filter(ImageFilter.GaussianBlur(1.2)), path)


def painting(path, seed, w=960, h=540, sky=(24, 30, 46), glow=(240, 190, 90)):
    rnd = random.Random(seed)
    img = Image.new("RGB", (w, h), sky)
    d = ImageDraw.Draw(img)
    for i in range(h):
        c = int(sky[0] + i / h * 60)
        d.line([(0, i), (w, i)], fill=(c, int(c * 0.9), int(c * 1.2)))
    d.ellipse([w - 260, 60, w - 170, 150], fill=(236, 228, 200))
    for i in range(14):
        x = i * 70 + rnd.randint(-10, 10)
        bh = rnd.randint(140, 300)
        d.rectangle([x, h - bh, x + 60, h], fill=(18 + i, 20 + i, 30 + i))
        for wy in range(h - bh + 20, h - 20, 34):
            if rnd.random() < 0.4:
                d.rectangle([x + 12, wy, x + 22, wy + 14], fill=glow)
    d.rectangle([0, h - 70, w, h], fill=(20, 40, 60))
    save(img, path)


def strip(path, colours, w=768, h=128):
    img = Image.new("RGB", (w, h))
    d = ImageDraw.Draw(img)
    step_w = w // len(colours)
    for i, c in enumerate(colours):
        d.rectangle([i * step_w, 0, (i + 1) * step_w, h], fill=c)
    save(img, path)


def blob(path, kb, seed):
    rnd = random.Random(seed)
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(bytes(rnd.getrandbits(8) for _ in range(kb * 1024)))


def text(path, body):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_text(body)


# ---------------------------------------------------------------- repos

def init(base, name, db):
    args = ["init", name]
    if db.db_host:
        args += ["--external-host", db.db_host, "--external-database", db.db_name or "buckets"]
        if db.db_user:
            args += ["--external-username", db.db_user]
    run(base, *args)
    return base / name


def canalgame(base, db):
    repo = init(base, "canalgame", db)
    b = lambda n: repo / n  # noqa: E731

    # Top level: concept feeds everything, engine is where it all lands.
    run(repo, "create", "concept")
    run(repo, "create", "engine")
    # Holding buckets. Two kinds of grouping cut across each other.
    run(repo, "create", "texturing", "--kind", "discipline")
    run(repo, "create", "modelling", "--kind", "discipline")
    run(repo, "create", "Act 1", "--kind", "place")
    run(repo, "create", "Island Market", "--kind", "place", "--in", "Act 1")
    run(repo, "create", "Lock 12", "--kind", "place", "--in", "Act 1")
    # Work buckets, each in one or more holders.
    work = {
        "brick": ["texturing", "Island Market", "Lock 12"],
        "foliage": ["texturing", "Island Market"],
        "moss decals": ["texturing"],
        "lanterns": ["texturing", "modelling", "Island Market"],
        "market stalls": ["modelling", "Island Market"],
        "lock gate": ["modelling", "Lock 12"],
        "boats": ["modelling", "Lock 12"],
    }
    for name, holders in work.items():
        args = ["create", name]
        for h in holders:
            args += ["--in", h]
        run(repo, *args)

    # Files.
    painting(b("concept") / "island_market_dusk.png", 3)
    painting(b("concept") / "lock_keeper_cottage.png", 9, glow=(255, 160, 80))
    strip(b("concept") / "colour_script_dusk.png", [(40, 44, 70), (90, 70, 90), (170, 90, 70), (230, 150, 80), (250, 210, 140)])
    text(b("concept") / "brief.md", "# Island Market\n\nDusk, wet cobbles, warm windows.\n")
    run(b("concept"), "commit", "Island Market mood paintings")

    text(b("texturing") / "texel_density.md", "# Texel density\n\n512 px per metre for hero walls, 256 for background.\n")
    run(b("texturing"), "commit", "Texel density guide")
    text(b("modelling") / "naming.md", "# Naming\n\nSM_ prefix for static meshes, _LOD0.._LOD2 for LODs.\n")
    run(b("modelling"), "commit", "Naming conventions")
    text(b("Act 1") / "beats.md", "# Act 1\n\n1. Arrive at Lock 12 at dusk\n2. Island Market opens\n")
    run(b("Act 1"), "commit", "Act 1 beat sheet")
    painting(b("Island Market") / "layout_topdown.png", 21, w=640, h=480)
    run(b("Island Market"), "commit", "Market layout")
    painting(b("Lock 12") / "blockout.png", 31, w=640, h=480, glow=(120, 200, 255))
    run(b("Lock 12"), "commit", "Lock 12 blockout")

    brick(b("brick") / "T_Brick_BaseColor.png", seed=4)
    normal(b("brick") / "T_Brick_Normal.png")
    brick(b("brick") / "T_Brick_Dark_BaseColor.png", hue_shift=-50, seed=7)
    run(b("brick"), "commit", "London stock brick, first pass")
    brick(b("brick") / "T_Brick_BaseColor.png", hue_shift=18, seed=5, mortar=9)
    run(b("brick"), "commit", "Warmer brick, wider mortar")

    leaves(b("foliage") / "T_Ivy_BaseColor.png", 1)
    normal(b("foliage") / "T_Ivy_Normal.png", fx=20, fy=20, strength=0.6)
    leaves(b("foliage") / "T_Fern_BaseColor.png", 2, base=(70, 110, 50))
    blob(b("foliage") / "ivy_cards.blend", 48, 3)
    text(b("foliage") / "notes.md", "Ivy grows up from the waterline, never on the lock gate.\n")
    run(b("foliage"), "commit", "Ivy and fern cards")

    for i in range(1, 4):
        flat(b("moss decals") / f"T_Moss_Decal_0{i}.png", (60 + i * 8, 90 + i * 6, 40), i)
    flat(b("moss decals") / "T_Moss_Atlas.png", (70, 96, 48), 9, size=512)
    run(b("moss decals"), "commit", "Moss decals and atlas")

    blob(b("lanterns") / "SM_Lantern.blend", 40, 4)
    flat(b("lanterns") / "T_Lantern_Emissive.png", (250, 190, 90), 5)
    run(b("lanterns"), "commit", "Lantern blockout")

    blob(b("market stalls") / "SM_Stall_A.blend", 64, 6)
    blob(b("market stalls") / "SM_Stall_B.blend", 60, 7)
    flat(b("market stalls") / "T_Awning_Stripes.png", (180, 60, 50), 8)
    run(b("market stalls"), "commit", "Two stall variants")

    blob(b("lock gate") / "SM_LockGate.blend", 96, 9)
    blob(b("lock gate") / "SM_LockGate_Paddle.blend", 32, 10)
    painting(b("lock gate") / "reference.png", 12, w=480, h=320)
    run(b("lock gate"), "commit", "Lock gate blockout")

    for part in ["Hull", "Cabin", "Tiller"]:
        blob(b("boats") / f"SM_Narrowboat_{part}.blend", 50, len(part))
    for lod in range(3):
        blob(b("boats") / "LODs" / f"SM_Narrowboat_Hull_LOD{lod}.fbx", 40 - lod * 12, lod)
    run(b("boats"), "commit", "Narrowboat with hull LODs")

    e = b("engine")
    blob(e / "Content" / "Maps" / "L_IslandMarket.umap", 256, 11)
    blob(e / "Content" / "Maps" / "L_Lock12.umap", 200, 12)
    blob(e / "Content" / "Props" / "SM_Bollard.uasset", 80, 13)
    text(e / "Config" / "DefaultGame.ini", "[/Script/EngineSettings.GeneralProjectSettings]\nProjectName=CanalGame\n")
    run(e, "commit", "Import first props")

    # Expectations, in every state.
    x = {}
    x["brick_set"] = expect(repo, "Brick set tiling at 2 m, with a dark variant", "engine", "brick", user="sam")
    x["moss_pass"] = expect(repo, "Moss and grime pass on the brick", "market stalls", "brick", user="sam")
    x["carpentry"] = expect(repo, "Market stall carpentry details", "market stalls", "concept", user="jo")
    x["ivy"] = expect(repo, "Ivy cards for the lock walls", "engine", "foliage", user="sam")
    x["gate"] = expect(repo, "Lock gate meshes, game ready", "engine", "lock gate", user="sam")
    x["hull"] = expect(repo, "Hull LODs", "engine", "boats", user="maya")
    x["lantern"] = expect(repo, "Lantern glow at dusk", "engine", "lanterns", user="maya")
    x["palette"] = expect(repo, "Island Market palette, warm reds", "brick", "concept", user="mara")
    x["tile"] = expect(repo, "Tile size agreed: 2 m", "brick", user="mara")
    x["atlas"] = expect(repo, "Decal atlas", "moss decals", user="mara")
    x["roots"] = expect(repo, "Moss at the ivy roots", "foliage", "moss decals", user="jo")
    x["colour"] = expect(repo, "Colour script for the dusk sequence", "concept", user="jo")
    x["dressing"] = expect(repo, "Island Market dressing pass", "engine", "Island Market", user="sam")
    x["beats"] = expect(repo, "Act 1 beat sheet signed off", "Lock 12", "Act 1", user="jo")
    x["awning"] = expect(repo, "Awning stripes match the palette", "market stalls", "texturing", user="jo")

    step(repo, x["brick_set"], "start", user="mara")
    step(repo, x["brick_set"], "deliver", "--file", "T_Brick_BaseColor.png", "--file", "T_Brick_Normal.png",
         "--file", "T_Brick_Dark_BaseColor.png", user="mara")
    step(repo, x["moss_pass"], "start", user="mara")
    step(repo, x["gate"], "start", user="sam")
    step(repo, x["gate"], "block", "--reason", "Waiting on the paddle rig from animation", user="sam")
    step(repo, x["hull"], "deliver", "--file", "LODs/SM_Narrowboat_Hull_LOD0.fbx", "--file", "LODs/SM_Narrowboat_Hull_LOD1.fbx",
         "--file", "LODs/SM_Narrowboat_Hull_LOD2.fbx", user="maya")
    step(repo, x["hull"], "accept", user="sam")
    step(repo, x["lantern"], "start", user="maya")
    step(repo, x["palette"], "deliver", "--file", "island_market_dusk.png", user="jo")
    step(repo, x["palette"], "accept", user="mara")
    step(repo, x["tile"], "deliver", user="mara")
    step(repo, x["atlas"], "deliver", "--file", "T_Moss_Atlas.png", user="mara")
    step(repo, x["roots"], "start", user="mara")
    step(repo, x["beats"], "deliver", "--file", "beats.md", user="jo")

    # Locks.
    run(e, "lock", "Content/Maps/L_IslandMarket.umap")
    run(e, "lock", "Content/Props/SM_Bollard.uasset", user="maya")
    run(b("lock gate"), "lock", "SM_LockGate.blend", user="sam")
    run(b("brick"), "lock", "T_Brick_Dark_BaseColor.png")

    # Uncommitted work so the Changes view and the map have something to show.
    brick(b("brick") / "T_Brick_BaseColor.png", hue_shift=30, seed=6, mortar=5)
    brick(b("brick") / "T_Brick_Moss_BaseColor.png", hue_shift=-20, seed=11, moss=0.6)
    blob(b("market stalls") / "SM_Stall_B.blend", 62, 70)
    text(b("concept") / "brief.md", "# Island Market\n\nDusk, wet cobbles, warm windows.\nAdd lanterns on the stalls.\n")
    return repo


def narrowboat(base, db):
    repo = init(base, "narrowboat", db)
    for name in ["reference", "hull", "interior", "rigging", "engine"]:
        run(repo, "create", name)
    b = lambda n: repo / n  # noqa: E731
    painting(b("reference") / "towpath.png", 41, glow=(255, 220, 150))
    text(b("reference") / "brief.md", "# Narrowboat\n\n57 ft, cruiser stern, Brunswick green.\n")
    run(b("reference"), "commit", "Reference board")
    blob(b("hull") / "SM_Hull.blend", 80, 1)
    flat(b("hull") / "T_Hull_Paint.png", (24, 72, 52), 2)
    run(b("hull"), "commit", "Hull blockout")
    blob(b("interior") / "SM_Galley.blend", 60, 3)
    flat(b("interior") / "T_Wood_Planks.png", (120, 80, 50), 4)
    run(b("interior"), "commit", "Galley")
    blob(b("rigging") / "RIG_Tiller.blend", 30, 5)
    run(b("rigging"), "commit", "Tiller rig")
    blob(b("engine") / "Content" / "Maps" / "L_Towpath.umap", 120, 6)
    run(b("engine"), "commit", "Towpath level")

    paint = expect(repo, "Brunswick green paint with brass trim", "hull", "reference", user="jo")
    hull = expect(repo, "Hull mesh, game ready", "engine", "hull", user="sam")
    galley = expect(repo, "Galley interior", "engine", "interior", user="sam")
    tiller = expect(repo, "Tiller rig that swings 90 degrees", "engine", "rigging", user="sam")
    planks = expect(repo, "Plank texture matching the reference", "interior", "reference", user="maya")
    expect(repo, "Mooring ropes on the hull", "rigging", "hull", user="jo")
    step(repo, paint, "deliver", "--file", "brief.md", user="jo")
    step(repo, paint, "accept", user="mara")
    step(repo, hull, "start", user="mara")
    step(repo, galley, "deliver", "--file", "SM_Galley.blend", user="maya")
    step(repo, tiller, "block", "--reason", "Needs the final hull shape", user="sam")
    step(repo, planks, "start", user="maya")
    run(b("hull"), "lock", "SM_Hull.blend", user="mara")
    flat(b("hull") / "T_Hull_Paint.png", (20, 80, 56), 9)
    return repo


def main():
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("base", nargs="?", default="/tmp/buckets-demo")
    p.add_argument("--flat", action="store_true", help="make narrowboat (no buckets in buckets) instead of canalgame")
    p.add_argument("--db-host", help="database host or socket folder (default: `buckets setup` settings)")
    p.add_argument("--db-name", help="database name")
    p.add_argument("--db-user", help="database user")
    a = p.parse_args()
    base = Path(a.base).resolve()
    base.mkdir(parents=True, exist_ok=True)
    name = "narrowboat" if a.flat else "canalgame"
    if (base / name).exists():
        sys.exit(f"{base / name} already exists")
    print(narrowboat(base, a) if a.flat else canalgame(base, a))


if __name__ == "__main__":
    main()
