#!/usr/bin/env python3
"""Rasterize real-world countries and terrain onto the game's hex grid.

Usage:
    python3 -I tools/gen_map.py DATA_DIR OUTPUT.map

DATA_DIR caches the downloaded source data (it is created if missing):
  - countries.geojson: Natural Earth 1:50m admin-0 countries (public domain)
  - landcover.png:     NASA GIBS MODIS IGBP land cover, 2024
  - terrarium/:        AWS Terrain Tiles elevation (Terrarium encoding)

Each hex gets the country whose polygon contains the hex center, and a
terrain type from elevation and land cover sampled across the hex. Short
sea gaps between separate landmasses become walkable shallows, and every
island is linked to other land that way. The map
uses a Lambert azimuthal equal-area projection centered on Europe, and the
hex layout must match src/hex.rs (pointy-top, odd rows shifted right).
"""

import json
import math
import os
import sys
import urllib.request

from PIL import Image

COUNTRIES_URL = (
    "https://raw.githubusercontent.com/nvkelso/natural-earth-vector/"
    "master/geojson/ne_50m_admin_0_countries.geojson"
)
# Land cover is fetched as one image in plain lon/lat over this box.
LC_WEST, LC_EAST, LC_SOUTH, LC_NORTH = -65.0, 85.0, 20.0, 85.0
LC_WIDTH, LC_HEIGHT = 3000, 1300
LANDCOVER_URL = (
    "https://gibs.earthdata.nasa.gov/wms/epsg4326/best/wms.cgi?SERVICE=WMS"
    "&VERSION=1.3.0&REQUEST=GetMap&LAYERS=MODIS_Combined_L3_IGBP_Land_Cover_Type_Annual"
    f"&CRS=EPSG:4326&BBOX={LC_SOUTH},{LC_WEST},{LC_NORTH},{LC_EAST}"
    f"&WIDTH={LC_WIDTH}&HEIGHT={LC_HEIGHT}&FORMAT=image/png&STYLES=&TIME=2024-01-01"
)
TILE_URL = "https://s3.amazonaws.com/elevation-tiles-prod/terrarium/{z}/{x}/{y}.png"
TILE_ZOOM = 5

# IGBP land cover classes, keyed by their GIBS colormap color.
LC_FOREST, LC_WETLAND, LC_URBAN, LC_BARREN, LC_OTHER, LC_WATER = range(6)
LC_COLORS = {
    (33, 138, 33): LC_FOREST,  # evergreen needleleaf
    (49, 204, 49): LC_FOREST,  # evergreen broadleaf
    (152, 204, 49): LC_FOREST,  # deciduous needleleaf
    (150, 250, 150): LC_FOREST,  # deciduous broadleaf
    (141, 186, 141): LC_FOREST,  # mixed
    (71, 131, 181): LC_WETLAND,
    (255, 0, 0): LC_URBAN,
    (191, 191, 189): LC_BARREN,
    (134, 202, 227): LC_WATER,
}

# Terrain codes written to the map file; must match Terrain::from_code in src/map.rs.
SEA, PLAINS, FOREST, HILLS, MOUNTAINS, MARSH, DESERT, URBAN = "~pfhmwdu"
# Sea divisions can walk across: short gaps between separate landmasses.
SHALLOWS = "s"
# Widest gap (in sea hexes) that becomes shallows.
MAX_SHALLOWS_GAP = 2

COLS = 110
# Projection center (degrees).
LON0, LAT0 = 15.0, 52.0
# Projected bounds, picked to frame Iceland/Iberia/North Africa to the Urals.
X_MIN, X_MAX = -0.50, 0.55
Y_MIN, Y_MAX = -0.33, 0.36

SQRT_3 = math.sqrt(3.0)

# Country colors: muted, well-spread hues at two lightness levels. Each
# country gets one its neighbours don't have (see `assign_colors`).
PALETTE = [
    (196, 120, 110), (110, 150, 196), (200, 180, 100), (130, 180, 120),
    (170, 120, 180), (210, 150, 90), (110, 170, 170), (180, 160, 140),
    (150, 110, 130), (225, 160, 160), (150, 185, 225), (165, 145, 90),
    (90, 140, 100), (200, 165, 215), (230, 195, 135), (80, 135, 140),
    (140, 120, 100), (215, 130, 165), (160, 200, 150), (120, 110, 170),
]


def project_inverse(x, y):
    """Inverse Lambert azimuthal equal-area: projected (x, y) -> (lon, lat)."""
    lam0, phi0 = math.radians(LON0), math.radians(LAT0)
    rho = math.hypot(x, y)
    if rho < 1e-12:
        return LON0, LAT0
    c = 2.0 * math.asin(min(1.0, rho / 2.0))
    phi = math.asin(
        math.cos(c) * math.sin(phi0) + y * math.sin(c) * math.cos(phi0) / rho
    )
    lam = lam0 + math.atan2(
        x * math.sin(c),
        rho * math.cos(phi0) * math.cos(c) - y * math.sin(phi0) * math.sin(c),
    )
    return math.degrees(lam), math.degrees(phi)


def ring_contains(ring, px, py):
    """Even-odd point-in-polygon test for one ring of [lon, lat] points."""
    inside = False
    j = len(ring) - 1
    for i in range(len(ring)):
        xi, yi = ring[i][0], ring[i][1]
        xj, yj = ring[j][0], ring[j][1]
        if (yi > py) != (yj > py) and px < (xj - xi) * (py - yi) / (yj - yi) + xi:
            inside = not inside
        j = i
    return inside


def load_countries(path):
    """Returns a list of (tag, name, color, polygons, bbox)."""
    with open(path, encoding="utf-8") as f:
        data = json.load(f)

    countries = []
    for feature in data["features"]:
        props = feature["properties"]
        geom = feature["geometry"]
        if geom is None:
            continue
        if geom["type"] == "Polygon":
            polygons = [geom["coordinates"]]
        elif geom["type"] == "MultiPolygon":
            polygons = geom["coordinates"]
        else:
            continue
        lons = [p[0] for poly in polygons for p in poly[0]]
        lats = [p[1] for poly in polygons for p in poly[0]]
        bbox = (min(lons), min(lats), max(lons), max(lats))
        color = PALETTE[0]  # replaced by assign_colors
        countries.append((props["ADM0_A3"], props["NAME"], color, polygons, bbox))
    return countries


def country_at(countries, lon, lat):
    for tag, _name, _color, polygons, (x0, y0, x1, y1) in countries:
        if not (x0 <= lon <= x1 and y0 <= lat <= y1):
            continue
        for poly in polygons:
            outer, holes = poly[0], poly[1:]
            if ring_contains(outer, lon, lat) and not any(
                ring_contains(h, lon, lat) for h in holes
            ):
                return tag
    return None


def assign_colors(grid):
    """Picks a color per country from PALETTE: never one a neighbouring
    country has, and among the rest the one whose other users are farthest
    away, so equal colors are rare and spread out. Big countries first."""
    cells = {}
    neighbours = {}
    for row, line in enumerate(grid):
        for col, tag in enumerate(line):
            if tag == "---":
                continue
            cells.setdefault(tag, []).append((col, row))
            # odd-r offset neighbours (odd rows are shifted right)
            if row % 2 == 0:
                deltas = [(1, 0), (-1, 0), (-1, -1), (0, -1), (-1, 1), (0, 1)]
            else:
                deltas = [(1, 0), (-1, 0), (0, -1), (1, -1), (0, 1), (1, 1)]
            for dc, dr in deltas:
                c, r = col + dc, row + dr
                if 0 <= r < len(grid) and 0 <= c < len(line):
                    other = grid[r][c]
                    if other not in ("---", tag):
                        neighbours.setdefault(tag, set()).add(other)
    centers = {
        tag: (sum(c for c, _ in cs) / len(cs), sum(r for _, r in cs) / len(cs))
        for tag, cs in cells.items()
    }
    colors = {}
    for tag in sorted(cells, key=lambda t: (-len(cells[t]), t)):
        taken = {colors[n] for n in neighbours.get(tag, ()) if n in colors}
        best, best_score = None, -1.0
        for color in PALETTE:
            if color in taken:
                continue
            same = [centers[t] for t, c in colors.items() if c == color]
            cx, cy = centers[tag]
            score = min((math.hypot(cx - x, cy - y) for x, y in same), default=1e9)
            if score > best_score:
                best, best_score = color, score
        colors[tag] = best or PALETTE[0]
    return colors


def odd_r_to_cube(col, row):
    x = col - (row - (row & 1)) // 2
    return x, -x - row, row


def cube_to_odd_r(x, _y, z):
    return x + (z - (z & 1)) // 2, z


def cube_round(x, y, z):
    rx, ry, rz = round(x), round(y), round(z)
    dx, dy, dz = abs(rx - x), abs(ry - y), abs(rz - z)
    if dx > dy and dx > dz:
        rx = -ry - rz
    elif dy > dz:
        ry = -rx - rz
    else:
        rz = -rx - ry
    return rx, ry, rz


def hex_line(a, b):
    """Hexes strictly between a and b (odd-r (col, row) pairs)."""
    ac, bc = odd_r_to_cube(*a), odd_r_to_cube(*b)
    n = max(abs(ac[i] - bc[i]) for i in range(3))
    # A tiny nudge so lines along hex edges round consistently.
    ac = (ac[0] + 1e-6, ac[1] + 2e-6, ac[2] - 3e-6)
    return [
        cube_to_odd_r(*cube_round(*(ac[i] + (bc[i] - ac[i]) * k / n for i in range(3))))
        for k in range(1, n)
    ]


def mark_shallows(grid, terrain):
    """Turns sea hexes on short straight gaps between two different
    landmasses (an island and the mainland, or two islands) into
    shallows, then links any landmass still cut off to the nearest other
    land with the shortest chain of shallows. Bays and coasts stay sea."""
    rows, cols = len(grid), len(grid[0])
    land = lambda c, r: 0 <= r < rows and 0 <= c < cols and terrain[r][c] not in (SEA, SHALLOWS)

    def neighbours(c, r):
        if r % 2 == 0:
            deltas = [(1, 0), (-1, 0), (-1, -1), (0, -1), (-1, 1), (0, 1)]
        else:
            deltas = [(1, 0), (-1, 0), (0, -1), (1, -1), (0, 1), (1, 1)]
        return [(c + dc, r + dr) for dc, dr in deltas]

    # Landmasses: connected groups of land hexes.
    mass = {}
    for r in range(rows):
        for c in range(cols):
            if land(c, r) and (c, r) not in mass:
                label = len(set(mass.values()))
                stack = [(c, r)]
                mass[(c, r)] = label
                while stack:
                    cell = stack.pop()
                    for n in neighbours(*cell):
                        if land(*n) and n not in mass:
                            mass[n] = label
                            stack.append(n)

    reach = MAX_SHALLOWS_GAP + 1
    marked = set()
    for (c, r), m in mass.items():
        ac = odd_r_to_cube(c, r)
        for dr in range(-reach, reach + 1):
            for dc in range(-reach - 1, reach + 2):
                b = (c + dc, r + dr)
                if not land(*b) or mass[b] <= m:
                    continue
                bc = odd_r_to_cube(*b)
                if max(abs(ac[i] - bc[i]) for i in range(3)) > reach:
                    continue
                between = hex_line((c, r), b)
                if between and all(terrain[y][x] == SEA for x, y in between):
                    marked.update(between)
    for x, y in marked:
        terrain[y][x] = SHALLOWS

    # Then make every landmass reachable: while land isn't all connected
    # (through land and shallows), give the smallest group the shortest
    # sea path to other walkable land.
    walkable = lambda c, r: 0 <= r < rows and 0 <= c < cols and terrain[r][c] != SEA
    while True:
        group = {}
        sizes = []
        for r in range(rows):
            for c in range(cols):
                if walkable(c, r) and (c, r) not in group:
                    label = len(sizes)
                    group[(c, r)] = label
                    stack, size = [(c, r)], 0
                    while stack:
                        cell = stack.pop()
                        size += 1
                        for nb in neighbours(*cell):
                            if walkable(*nb) and nb not in group:
                                group[nb] = label
                                stack.append(nb)
                    sizes.append(size)
        if len(sizes) <= 1:
            break
        # The smallest group reaches out to the nearest other walkable hex.
        g = min(range(len(sizes)), key=lambda i: sizes[i])
        frontier = [cell for cell, label in group.items() if label == g]
        came = {cell: None for cell in frontier}
        found = None
        i = 0
        while found is None and i < len(frontier):
            cell = frontier[i]
            i += 1
            for nb in neighbours(*cell):
                c, r = nb
                if not (0 <= r < rows and 0 <= c < cols) or nb in came:
                    continue
                came[nb] = cell
                if walkable(c, r):
                    found = nb
                    break
                frontier.append(nb)
        if found is None:
            break
        cell = came[found]
        while came[cell] is not None:
            terrain[cell[1]][cell[0]] = SHALLOWS
            marked.add(cell)
            cell = came[cell]
    return len(marked)


def download(url, path):
    if os.path.exists(path):
        return
    print(f"downloading {url}", file=sys.stderr)
    req = urllib.request.Request(url, headers={"User-Agent": "hex-map-generator"})
    with urllib.request.urlopen(req, timeout=60) as resp, open(path + ".part", "wb") as f:
        f.write(resp.read())
    os.replace(path + ".part", path)


class Elevation:
    """Elevation in meters from cached Terrarium tiles."""

    def __init__(self, cache_dir):
        self.dir = cache_dir
        self.tiles = {}
        os.makedirs(cache_dir, exist_ok=True)

    def tile(self, x, y):
        key = (x, y)
        if key not in self.tiles:
            path = os.path.join(self.dir, f"{TILE_ZOOM}_{x}_{y}.png")
            download(TILE_URL.format(z=TILE_ZOOM, x=x, y=y), path)
            self.tiles[key] = Image.open(path).convert("RGB").load()
        return self.tiles[key]

    def at(self, lon, lat):
        n = 2**TILE_ZOOM
        fx = (lon + 180.0) / 360.0 * n
        lat_r = math.radians(lat)
        fy = (1.0 - math.asinh(math.tan(lat_r)) / math.pi) / 2.0 * n
        tx, ty = int(fx), int(fy)
        px = min(255, int((fx - tx) * 256))
        py = min(255, int((fy - ty) * 256))
        r, g, b = self.tile(tx, ty)[px, py]
        return r * 256 + g + b / 256 - 32768


class LandCover:
    def __init__(self, path):
        self.pixels = Image.open(path).convert("RGB").load()

    def at(self, lon, lat):
        assert LC_WEST <= lon <= LC_EAST and LC_SOUTH <= lat <= LC_NORTH, (lon, lat)
        x = min(LC_WIDTH - 1, int((lon - LC_WEST) / (LC_EAST - LC_WEST) * LC_WIDTH))
        y = min(LC_HEIGHT - 1, int((LC_NORTH - lat) / (LC_NORTH - LC_SOUTH) * LC_HEIGHT))
        return LC_COLORS.get(self.pixels[x, y], LC_OTHER)


def sample_offsets(size):
    """Points spread over a pointy-top hex of the given size, as (dx, dy)."""
    points = []
    steps = 4
    for i in range(-steps, steps + 1):
        for j in range(-steps, steps + 1):
            dx = i / steps * size * SQRT_3 / 2
            dy = j / steps * size
            # Keep points inside the hex (pointy-top: |dy| + |dx|/sqrt3 <= size).
            if abs(dx) <= size * SQRT_3 / 2 and abs(dy) + abs(dx) / SQRT_3 <= size:
                points.append((dx, dy))
    return points


def classify(elevations, covers):
    """Picks a terrain type from samples taken across one land hex."""
    n = len(covers)
    elevations = sorted(elevations)
    # Robust "high" and "low" points, ignoring the most extreme samples.
    high = elevations[int(len(elevations) * 0.9)]
    low = elevations[int(len(elevations) * 0.1)]
    relief = high - low
    share = lambda cls: sum(1 for c in covers if c == cls) / n

    if high > 1800 or relief > 1200:
        return MOUNTAINS
    if high > 700 or relief > 450:
        return HILLS
    if share(LC_WETLAND) > 0.25:
        return MARSH
    if share(LC_URBAN) > 0.15:
        return URBAN
    if share(LC_BARREN) > 0.5:
        return DESERT
    if share(LC_FOREST) > 0.4:
        return FOREST
    return PLAINS


def main():
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    data_dir, out_path = sys.argv[1], sys.argv[2]
    os.makedirs(data_dir, exist_ok=True)
    countries_path = os.path.join(data_dir, "countries.geojson")
    landcover_path = os.path.join(data_dir, "landcover.png")
    download(COUNTRIES_URL, countries_path)
    download(LANDCOVER_URL, landcover_path)

    countries = load_countries(countries_path)
    elevation = Elevation(os.path.join(data_dir, "terrarium"))
    landcover = LandCover(landcover_path)

    # Hex size (center to corner) so that COLS hexes span the width.
    size = (X_MAX - X_MIN) / (SQRT_3 * (COLS + 0.5))
    rows = int((Y_MAX - Y_MIN) / (1.5 * size)) + 1
    offsets = sample_offsets(size)

    grid = []
    terrain = []
    used = set()
    for row in range(rows):
        owners = []
        terrains = []
        for col in range(COLS):
            shift = 0.5 if row % 2 == 1 else 0.0
            x = X_MIN + size * SQRT_3 * (col + shift)
            y = Y_MAX - size * 1.5 * row  # row 0 is the north edge
            lon, lat = project_inverse(x, y)
            tag = country_at(countries, lon, lat)
            if tag:
                used.add(tag)
                samples = [project_inverse(x + dx, y - dy) for dx, dy in offsets]
                elevations = [elevation.at(lo, la) for lo, la in samples]
                covers = [landcover.at(lo, la) for lo, la in samples]
                terrains.append(classify(elevations, covers))
            else:
                terrains.append(SEA)
            owners.append(tag or "---")
        grid.append(owners)
        terrain.append(terrains)
    shallows = mark_shallows(grid, terrain)
    print(f"{shallows} shallows hexes", file=sys.stderr)

    with open(out_path, "w", encoding="utf-8") as out:
        out.write("# Generated by tools/gen_map.py. Sources:\n")
        out.write("#   borders: Natural Earth 1:50m admin-0 countries (public domain)\n")
        out.write("#   land cover: NASA GIBS, MODIS MCD12Q1 IGBP land cover 2024\n")
        out.write("#   elevation: AWS Terrain Tiles / Mapzen (SRTM, GMTED2010, ETOPO1 and others)\n")
        out.write(f"size {COLS} {rows}\n")
        colors = assign_colors(grid)
        for tag, name, _color, _polys, _bbox in sorted(countries):
            if tag in used:
                r, g, b = colors[tag]
                out.write(f"country {tag} {r} {g} {b} {name}\n")
        out.write("grid\n")
        for line in grid:
            out.write(" ".join(line) + "\n")
        out.write("terrain\n")
        for line in terrain:
            out.write("".join(line) + "\n")

    counts = {}
    for line in terrain:
        for t in line:
            counts[t] = counts.get(t, 0) + 1
    print(f"{COLS}x{rows} hexes, {len(used)} countries, terrain {counts}", file=sys.stderr)


if __name__ == "__main__":
    main()
