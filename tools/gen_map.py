#!/usr/bin/env python3
"""Rasterize real-world countries and terrain onto the game's hex grid.

Usage:
    python3 -I tools/gen_map.py DATA_DIR OUTPUT.map [1936]

With 1936, land and terrain stay the same but each land hex is owned by
its country of 1936: see `owner_1936`. Those borders are this project's
own, drawn from historical facts.

DATA_DIR caches the downloaded source data (it is created if missing):
  - countries.geojson: Natural Earth 1:50m admin-0 countries (public domain)
  - landcover.png:     NASA GIBS MODIS IGBP land cover, 2024
  - terrarium/:        AWS Terrain Tiles elevation (Terrarium encoding)

Each hex gets the country whose polygon contains the hex center, and a
terrain type from elevation and land cover sampled across the hex. The
land hex at (or nearest) each city in `CITIES` is made urban too, since
land cover alone misses compact cities. Short
sea gaps between separate landmasses become walkable shallows, and every
island is linked to other land that way. Land of a country that can only
be reached through another country (Sardinia past French Corsica) also
gets shallows straight to the rest of its country, if close. The map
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
# Longest sea route (in sea hexes) that links a country's cut-off land
# to the rest of it. Farther land (Iceland, overseas colonies) stays cut off.
MAX_OWN_LINK = 6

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


def project_forward(lon, lat):
    """Lambert azimuthal equal-area: (lon, lat) -> projected (x, y)."""
    lam0, phi0 = math.radians(LON0), math.radians(LAT0)
    lam, phi = math.radians(lon), math.radians(lat)
    cos_c = math.sin(phi0) * math.sin(phi) + math.cos(phi0) * math.cos(phi) * math.cos(lam - lam0)
    k = math.sqrt(2.0 / (1.0 + cos_c))
    x = k * math.cos(phi) * math.sin(lam - lam0)
    y = k * (math.cos(phi0) * math.sin(phi) - math.sin(phi0) * math.cos(phi) * math.cos(lam - lam0))
    return x, y


# Major cities of the 1930s (capitals and big industrial centres), as
# (name, lon, lat). Each makes the nearest land hex of its own country
# urban (for coastal cities that may be a hex or two away).
CITIES = [
    # Britain and Ireland
    ("London", -0.13, 51.51), ("Birmingham", -1.90, 52.48), ("Manchester", -2.24, 53.48),
    ("Liverpool", -2.98, 53.41), ("Leeds", -1.55, 53.80), ("Sheffield", -1.47, 53.38),
    ("Newcastle", -1.61, 54.98), ("Glasgow", -4.25, 55.86), ("Bristol", -2.59, 51.45),
    ("Dublin", -6.26, 53.35), ("Belfast", -5.93, 54.60),
    # France and French North Africa
    ("Paris", 2.35, 48.86), ("Lyon", 4.84, 45.76), ("Marseille", 5.37, 43.30),
    ("Lille", 3.06, 50.63), ("Bordeaux", -0.58, 44.84), ("Toulouse", 1.44, 43.60),
    ("Nantes", -1.55, 47.22), ("Strasbourg", 7.75, 48.57), ("Algiers", 3.06, 36.75),
    ("Oran", -0.64, 35.70), ("Tunis", 10.18, 36.81),
    # Low countries and Switzerland
    ("Amsterdam", 4.90, 52.37), ("Rotterdam", 4.48, 51.92), ("Brussels", 4.35, 50.85),
    ("Antwerp", 4.40, 51.22), ("Luxembourg", 6.13, 49.61), ("Zurich", 8.54, 47.37),
    ("Bern", 7.45, 46.95), ("Geneva", 6.14, 46.20),
    # Germany
    ("Berlin", 13.40, 52.52), ("Hamburg", 9.99, 53.55), ("Munich", 11.58, 48.14),
    ("Cologne", 6.96, 50.94), ("Essen", 7.01, 51.46), ("Dortmund", 7.47, 51.51),
    ("Dusseldorf", 6.77, 51.23), ("Frankfurt", 8.68, 50.11), ("Stuttgart", 9.18, 48.78),
    ("Leipzig", 12.37, 51.34), ("Dresden", 13.74, 51.05), ("Breslau", 17.04, 51.11),
    ("Konigsberg", 20.51, 54.71), ("Hanover", 9.73, 52.37), ("Nuremberg", 11.08, 49.45),
    ("Bremen", 8.80, 53.08),
    # Italy
    ("Rome", 12.50, 41.90), ("Milan", 9.19, 45.46), ("Turin", 7.69, 45.07),
    ("Genoa", 8.93, 44.41), ("Naples", 14.27, 40.85), ("Venice", 12.33, 45.44),
    ("Florence", 11.26, 43.77), ("Bologna", 11.34, 44.49), ("Palermo", 13.36, 38.12),
    # Iberia
    ("Madrid", -3.70, 40.42), ("Barcelona", 2.17, 41.39), ("Valencia", -0.38, 39.47),
    ("Seville", -5.98, 37.39), ("Bilbao", -2.93, 43.26), ("Lisbon", -9.14, 38.72),
    ("Porto", -8.61, 41.15),
    # Central Europe
    ("Vienna", 16.37, 48.21), ("Prague", 14.42, 50.08), ("Brno", 16.61, 49.20),
    ("Budapest", 19.04, 47.50), ("Warsaw", 21.01, 52.23), ("Lodz", 19.46, 51.76),
    ("Krakow", 19.94, 50.06), ("Lwow", 24.03, 49.84),
    # Nordic and Baltic
    ("Copenhagen", 12.57, 55.68), ("Oslo", 10.75, 59.91), ("Stockholm", 18.07, 59.33),
    ("Gothenburg", 11.97, 57.71), ("Helsinki", 24.94, 60.17), ("Tallinn", 24.75, 59.44),
    ("Riga", 24.11, 56.95), ("Kaunas", 23.90, 54.90),
    # Soviet Union
    ("Moscow", 37.62, 55.76), ("Leningrad", 30.32, 59.94), ("Kiev", 30.52, 50.45),
    ("Kharkov", 36.23, 50.00), ("Stalingrad", 44.52, 48.71), ("Gorky", 44.00, 56.33),
    ("Rostov", 39.72, 47.24), ("Odessa", 30.73, 46.48), ("Dnepropetrovsk", 35.05, 48.46),
    ("Stalino", 37.80, 48.00), ("Minsk", 27.56, 53.90), ("Kazan", 49.11, 55.80),
    ("Kuibyshev", 50.10, 53.20), ("Baku", 49.87, 40.41), ("Tiflis", 44.79, 41.72),
    # Balkans and Turkey
    ("Bucharest", 26.10, 44.43), ("Sofia", 23.32, 42.70), ("Belgrade", 20.46, 44.79),
    ("Zagreb", 15.98, 45.81), ("Athens", 23.73, 37.98), ("Salonika", 22.94, 40.64),
    ("Tirana", 19.82, 41.33), ("Istanbul", 28.98, 41.01), ("Ankara", 32.85, 39.93),
    ("Izmir", 27.14, 38.42),
    # Middle East
    ("Baghdad", 44.37, 33.31), ("Tehran", 51.39, 35.69),
]


# How far (in hexes) a city's hex may be from the city.
MAX_CITY_DISTANCE = 3.0


def place_cities(grid, terrain, size, owner_of):
    """Makes the land hex nearest each city in `CITIES` urban: one of the
    country `owner_of(lon, lat)` names (any land if none), at most
    `MAX_CITY_DISTANCE` hexes away. Returns how many cities were placed."""
    centers = []
    for row, line in enumerate(grid):
        for col, tag in enumerate(line):
            if tag != "---" and terrain[row][col] not in (SEA, SHALLOWS):
                shift = 0.5 if row % 2 == 1 else 0.0
                x = X_MIN + size * SQRT_3 * (col + shift)
                y = Y_MAX - size * 1.5 * row
                centers.append((x, y, row, col))
    placed = 0
    for name, lon, lat in CITIES:
        px, py = project_forward(lon, lat)
        tag = owner_of(lon, lat)
        candidates = [
            ((x - px) ** 2 + (y - py) ** 2, r, c)
            for x, y, r, c in centers
            if tag is None or grid[r][c] == tag
        ]
        dist, row, col = min(candidates, default=(math.inf, 0, 0))
        if dist <= (MAX_CITY_DISTANCE * SQRT_3 * size) ** 2:
            terrain[row][col] = URBAN
            placed += 1
        else:
            print(f"{name}: no land hex nearby", file=sys.stderr)
    return placed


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


# --- 1936 borders -------------------------------------------------------
#
# Each land hex keeps its modern Natural Earth country unless one of the
# regions below covers it: a polygon of (lon, lat) points, traced through
# towns on either side of the 1936 border. A region only applies to land of
# the modern countries it lists; the first matching region wins. Modern
# countries are then mapped by MODERN_TO_1936. Colonies, mandates and
# protectorates go to the country ruling them.

# Interwar Poland (1922-1938), from the Baltic coast of the Corridor
# clockwise. Danzig, left out, counts as German here.
POLAND_1936 = [
    (17.9, 54.9), (18.6, 54.9), (18.57, 54.47), (18.35, 54.3), (18.6, 54.17),
    (18.85, 54.0), (18.95, 53.6), (19.25, 53.45), (19.6, 53.4), (20.0, 53.3),
    (20.8, 53.27), (21.3, 53.3), (21.8, 53.45), (22.1, 53.55), (22.55, 53.75),
    (22.65, 54.1), (22.8, 54.36), (23.5, 54.15), (23.9, 54.1), (24.1, 54.15),
    (24.3, 54.4), (24.75, 54.8), (25.3, 55.1), (25.7, 55.35), (26.2, 55.5),
    (26.6, 55.7), (27.6, 55.8), (28.15, 55.75), (28.0, 55.3), (27.85, 54.85),
    (27.4, 54.3), (27.35, 54.1), (27.2, 53.85), (26.95, 53.5), (27.0, 53.2),
    (27.3, 52.95), (27.4, 52.5), (27.6, 52.1), (28.0, 52.0), (27.5, 51.5),
    (27.3, 51.1), (27.35, 50.6), (26.9, 50.25), (26.6, 50.05), (26.25, 49.6),
    (26.1, 49.1), (26.25, 48.75), (26.35, 48.6), (25.7, 48.6), (25.3, 48.3),
    (24.9, 47.85), (24.6, 47.6), (22.0, 48.8), (18.5, 49.3), (18.35, 49.95),
    (18.45, 50.1), (18.7, 50.2), (18.85, 50.32), (18.75, 50.45), (18.6, 50.75),
    (18.3, 51.0), (18.0, 51.15), (17.85, 51.3), (17.75, 51.45), (17.3, 51.62),
    (16.85, 51.55), (16.45, 51.75), (16.25, 51.85), (16.0, 52.1), (15.85, 52.3),
    (15.8, 52.6), (16.1, 52.85), (16.6, 53.0), (16.95, 53.1), (17.3, 53.3),
    (17.45, 53.7), (17.65, 54.05), (17.85, 54.4),
]
REGIONS_1936 = [
    # Carpathian Ruthenia: Czechoslovak until 1939.
    ("CSK", {"UKR"}, [
        (22.15, 48.4), (22.55, 49.1), (22.9, 49.0), (23.5, 48.7), (24.6, 48.0),
        (24.9, 47.75), (24.0, 47.9), (23.3, 48.0), (22.8, 47.9), (22.3, 48.1),
    ]),
    # Bessarabia and Northern Bukovina: Romanian, up to the Dniester.
    ("ROU", {"UKR", "MDA"}, [
        (24.9, 47.85), (25.2, 48.2), (25.55, 48.45), (25.75, 48.65), (26.2, 48.62),
        (26.6, 48.55), (27.5, 48.45), (27.8, 48.15), (28.3, 47.9), (28.9, 47.45), (29.2, 47.05),
        (29.6, 46.85), (29.95, 46.45), (30.15, 46.25), (30.5, 46.05),
        (30.2, 45.85), (29.7, 45.4), (29.7, 45.1), (28.0, 45.3), (26.5, 47.0),
    ]),
    # Southern Dobruja: Romanian 1913-1940.
    ("ROU", {"BGR"}, [
        (26.4, 44.15), (27.0, 44.2), (28.7, 44.0), (28.7, 43.35), (28.0, 43.33),
        (27.3, 43.6), (26.6, 43.95),
    ]),
    ("POL", {"POL", "LTU", "BLR", "UKR"}, POLAND_1936),
    # East Prussia's northern half (today's Kaliningrad).
    ("DEU", {"RUS"}, [(19.5, 54.3), (22.9, 54.4), (22.9, 55.4), (19.5, 55.4)]),
    # Finnish Karelia (the Karelian Isthmus and north of Lake Ladoga).
    ("FIN", {"RUS"}, [
        (27.7, 60.4), (29.6, 60.1), (30.1, 60.2), (30.5, 60.5), (31.0, 60.6),
        (32.1, 61.35), (31.2, 62.1), (30.5, 62.2), (29.0, 61.2),
    ]),
    # Salla and Petsamo.
    ("FIN", {"RUS"}, [(29.2, 66.5), (30.1, 66.6), (30.2, 67.2), (29.3, 67.2)]),
    ("FIN", {"RUS"}, [
        (28.4, 69.0), (28.9, 68.8), (30.9, 68.8), (31.5, 69.3), (32.4, 69.5),
        (32.4, 70.0), (29.0, 69.9),
    ]),
    # Estonian Petseri and Narva's east bank.
    ("EST", {"RUS"}, [(27.3, 57.55), (27.9, 57.55), (28.1, 57.9), (27.7, 58.0)]),
    ("EST", {"RUS"}, [(28.0, 59.5), (28.3, 59.45), (28.35, 59.0), (28.0, 59.0)]),
    # The Julian March, Istria, Fiume and the Kvarner islands: Italian.
    ("ITA", {"SVN", "HRV"}, [
        (13.6, 46.55), (13.85, 46.4), (14.05, 46.15), (14.15, 45.9), (14.35, 45.65),
        (14.45, 45.38), (14.55, 45.3), (14.5, 44.5), (13.5, 44.6), (13.3, 45.6),
    ]),
    # The Dodecanese: Italian 1912-1947.
    ("ITA", {"GRC"}, [
        (26.3, 37.45), (27.4, 37.45), (28.6, 36.6), (29.7, 36.2), (28.5, 35.3),
        (26.6, 35.3), (26.3, 36.3),
    ]),
    # Hatay: part of French Syria until 1938.
    ("FRA", {"TUR"}, [
        (35.75, 35.85), (36.7, 35.9), (36.65, 36.5), (36.5, 36.9), (35.9, 36.95),
        (35.8, 36.3),
    ]),
    # Spanish Morocco, the northern strip.
    ("ESP", {"MAR"}, [
        (-6.5, 35.0), (-5.5, 34.95), (-4.5, 34.95), (-3.5, 34.85), (-2.2, 35.05),
        (-2.3, 36.2), (-6.5, 36.2),
    ]),
]
# Modern country -> 1936 owner, for land no region covers. Countries not
# listed keep their tag and name.
MODERN_TO_1936 = {
    "POL": "DEU",  # Pomerania, Silesia and East Prussia's southern half
    "CZE": "CSK", "SVK": "CSK",
    "SVN": "YUG", "HRV": "YUG", "BIH": "YUG", "SRB": "YUG", "MNE": "YUG",
    "MKD": "YUG", "KOS": "YUG",
    "RUS": "SOV", "BLR": "SOV", "UKR": "SOV", "MDA": "SOV", "GEO": "SOV",
    "ARM": "SOV", "AZE": "SOV", "KAZ": "SOV", "TKM": "SOV", "UZB": "SOV",
    "KGZ": "SOV", "TJK": "SOV",
    "ISL": "DNK", "FRO": "DNK", "GRL": "DNK",
    "DZA": "FRA", "TUN": "FRA", "MAR": "FRA", "SYR": "FRA", "LBN": "FRA",
    "LBY": "ITA",
    "EGY": "GBR", "ISR": "GBR", "PSX": "GBR", "JOR": "GBR", "CYP": "GBR",
    "CYN": "GBR", "MLT": "GBR", "KWT": "GBR", "QAT": "GBR", "BHR": "GBR",
    "ARE": "GBR", "SAH": "ESP",
}
# Names of 1936 countries that no longer exist.
NAMES_1936 = {"CSK": "Czechoslovakia", "YUG": "Yugoslavia", "SOV": "Soviet Union"}


def owner_1936(modern_tag, lon, lat):
    """The 1936 owner of a land point that is in `modern_tag` today."""
    for owner, modern_tags, polygon in REGIONS_1936:
        if modern_tag in modern_tags and ring_contains(polygon, lon, lat):
            return owner
    return MODERN_TO_1936.get(modern_tag, modern_tag)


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


def link_own_land(grid, terrain):
    """Gives every part of a country that can't be reached from the rest
    of it over its own land and shallows (only through foreign land) the
    shortest sea route to the rest, as shallows, if at most MAX_OWN_LINK
    sea hexes long. Returns how many hexes became shallows."""
    rows, cols = len(grid), len(grid[0])
    inside = lambda c, r: 0 <= r < rows and 0 <= c < cols

    def neighbours(c, r):
        if r % 2 == 0:
            deltas = [(1, 0), (-1, 0), (-1, -1), (0, -1), (-1, 1), (0, 1)]
        else:
            deltas = [(1, 0), (-1, 0), (0, -1), (1, -1), (0, 1), (1, 1)]
        return [(c + dc, r + dr) for dc, dr in deltas if inside(c + dc, r + dr)]

    def parts(tag):
        """The country's land in groups joined by its land and shallows,
        largest first."""
        own = {(c, r) for r in range(rows) for c in range(cols) if grid[r][c] == tag}
        seen, groups = set(), []
        for start in sorted(own):
            if start in seen:
                continue
            seen.add(start)
            stack, group = [start], set()
            while stack:
                cell = stack.pop()
                if cell in own:
                    group.add(cell)
                for nb in neighbours(*cell):
                    c, r = nb
                    if nb not in seen and (nb in own or terrain[r][c] == SHALLOWS):
                        seen.add(nb)
                        stack.append(nb)
            groups.append(group)
        groups.sort(key=lambda g: (-len(g), min(g)))
        return own, groups

    added = 0
    for tag in sorted({t for row in grid for t in row if t != "---"}):
        # Smallest part first; each link can join parts, so look again.
        tried = set()
        while True:
            own, groups = parts(tag)
            cut_off = [g for g in groups[1:] if min(g) not in tried]
            if not cut_off:
                break
            group = cut_off[-1]
            tried.add(min(group))
            # Breadth-first over open water to the country's other land.
            came = {cell: None for cell in group}
            frontier = sorted(group)
            depth = {cell: 0 for cell in group}
            found = None
            i = 0
            while found is None and i < len(frontier):
                cell = frontier[i]
                i += 1
                if depth[cell] > MAX_OWN_LINK:
                    break
                for nb in neighbours(*cell):
                    c, r = nb
                    if nb in came:
                        continue
                    if nb in own and nb not in group:
                        if depth[cell] <= MAX_OWN_LINK:
                            came[nb] = cell
                            found = nb
                        break
                    if grid[r][c] == "---":
                        came[nb] = cell
                        depth[nb] = depth[cell] + 1
                        frontier.append(nb)
            if found is None:
                continue
            cell = came[found]
            while came[cell] is not None:
                if terrain[cell[1]][cell[0]] == SEA:
                    terrain[cell[1]][cell[0]] = SHALLOWS
                    added += 1
                cell = came[cell]
    return added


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
    # Before hills: cities often stand among hills.
    if share(LC_URBAN) > 0.15:
        return URBAN
    if high > 700 or relief > 450:
        return HILLS
    if share(LC_WETLAND) > 0.25:
        return MARSH
    if share(LC_BARREN) > 0.5:
        return DESERT
    if share(LC_FOREST) > 0.4:
        return FOREST
    return PLAINS


def main():
    if len(sys.argv) not in (3, 4) or sys.argv[3:] not in ([], ["1936"]):
        sys.exit(__doc__)
    data_dir, out_path = sys.argv[1], sys.argv[2]
    year_1936 = sys.argv[3:] == ["1936"]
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
            if tag and year_1936:
                tag = owner_1936(tag, lon, lat)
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
    linked = link_own_land(grid, terrain)
    print(f"{linked} shallows hexes link countries' cut-off land", file=sys.stderr)
    def owner_of(lon, lat):
        # A coastal city can fall just outside its country's coastline:
        # then try points around it, nearest first.
        for d in (0.0, 0.1, 0.2, 0.3):
            for dlon, dlat in ((0, 0), (d, 0), (-d, 0), (0, d), (0, -d)):
                tag = country_at(countries, lon + dlon, lat + dlat)
                if tag:
                    return owner_1936(tag, lon, lat) if year_1936 else tag
        return None

    placed = place_cities(grid, terrain, size, owner_of)
    print(f"{placed} of {len(CITIES)} cities placed", file=sys.stderr)

    with open(out_path, "w", encoding="utf-8") as out:
        out.write("# Generated by tools/gen_map.py. Sources:\n")
        out.write("#   borders: Natural Earth 1:50m admin-0 countries (public domain)\n")
        if year_1936:
            out.write("#     moved to 1936 by this project's own rules (tools/gen_map.py)\n")
        out.write("#   land cover: NASA GIBS, MODIS MCD12Q1 IGBP land cover 2024\n")
        out.write("#   elevation: AWS Terrain Tiles / Mapzen (SRTM, GMTED2010, ETOPO1 and others)\n")
        out.write(f"size {COLS} {rows}\n")
        colors = assign_colors(grid)
        names = {tag: name for tag, name, _c, _p, _b in countries} | NAMES_1936
        for tag in sorted(used):
            r, g, b = colors[tag]
            out.write(f"country {tag} {r} {g} {b} {names[tag]}\n")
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
