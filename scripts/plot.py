"""Draw figures/error-by-frequency.svg from results/sweep.csv (Python standard library only)."""
import csv
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
SOURCE = ROOT / "results" / "sweep.csv"
TARGET = ROOT / "figures" / "error-by-frequency.svg"

FONT = "-apple-system, BlinkMacSystemFont, 'Segoe UI', Helvetica, Arial, sans-serif"
INK, MUTED, GRID, AXIS = "#1f2328", "#57606a", "#eaeef2", "#8c959f"
LINE, BAND = "#0969da", "#eef1f4"

WIDTH = 780
LEFT, RIGHT = 76, 756
TOP, PANEL, GAP = 96, 118, 44
X_MAX = 2.2
Y_MIN, Y_MAX = -240, 0
TABLES = {"Periodic": "every phase stored", "Interpolated": "phases blended"}


def khz(hz: str) -> str:
    return f"{int(hz) / 1000:g}"


def x_at(position: float) -> float:
    return LEFT + position / X_MAX * (RIGHT - LEFT)


def text(x: float, y: float, content: str, style: str, anchor: str = "start") -> str:
    return f'<text x="{x:.1f}" y="{y:.1f}" class="{style}" text-anchor="{anchor}">{content}</text>'


def line(x1: float, y1: float, x2: float, y2: float, color: str, extra: str = "") -> str:
    return f'<line x1="{x1:.1f}" y1="{y1:.1f}" x2="{x2:.1f}" y2="{y2:.1f}" stroke="{color}"{extra}/>'


def panel(top: float, key: tuple, points: list) -> list:
    def y_at(db: float) -> float:
        return top + (Y_MAX - db) / (Y_MAX - Y_MIN) * PANEL

    source, target, table = key
    end = int(source) / min(int(source), int(target))
    parts = [
        text(LEFT, top - 10, f"{khz(source)} → {khz(target)} kHz", "head"),
        text(RIGHT, top - 10, TABLES[table], "note", "end"),
        f'<rect x="{x_at(0.9):.1f}" y="{top}" width="{x_at(1.0) - x_at(0.9):.1f}" height="{PANEL}" fill="{BAND}"/>',
    ]
    for db in range(Y_MIN, Y_MAX + 1, 60):
        design = db == -180
        color, extra = (AXIS, ' stroke-dasharray="4,4"') if design else (GRID, "")
        parts.append(line(LEFT, y_at(db), RIGHT, y_at(db), color, extra))
        parts.append(text(LEFT - 10, y_at(db) + 4, f"{db}".replace("-", "−"), "tick", "end"))
    path = " ".join(f"{x_at(x):.1f},{y_at(y):.1f}" for x, y in points)
    parts.append(f'<polyline points="{path}" fill="none" stroke="{LINE}" stroke-width="1.8" stroke-linejoin="round"/>')
    if end < 2:
        parts.append(line(x_at(end), top, x_at(end), top + PANEL, AXIS))
        parts.append(text(x_at(end) + 8, y_at(-90) + 4, "no higher tones in the input", "note"))
    return parts


def main() -> None:
    series: dict = {}
    with SOURCE.open(encoding="utf-8", newline="") as file:
        for row in csv.DictReader(file):
            key = (row["input_hz"], row["output_hz"], row["table"])
            series.setdefault(key, []).append((float(row["tone_over_lower_nyquist"]), float(row["error_db"])))

    bottom = TOP + len(series) * PANEL + (len(series) - 1) * GAP
    height = bottom + 58
    parts = [
        f'<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 {WIDTH} {height}" width="{WIDTH}" height="{height}" role="img" aria-labelledby="title desc">',
        '<title id="title">Conversion error by tone frequency for three rate pairs</title>',
        '<desc id="desc">Below 0.9 and above 1.0 of the lower Nyquist frequency the error stays near or below −180 dB. Between them it rises to 0 dB, where the filter fades out.</desc>',
        f"<style>text {{ font-family: {FONT}; fill: {INK}; }} .title {{ font-size: 15px; font-weight: 600; }} "
        f".head {{ font-size: 12.5px; font-weight: 600; }} .note {{ font-size: 11.5px; fill: {MUTED}; }} "
        f".tick {{ font-size: 11px; fill: {MUTED}; font-variant-numeric: tabular-nums; }}</style>",
        f'<rect x="0.5" y="0.5" width="{WIDTH - 1}" height="{height - 1}" rx="8" fill="#ffffff" stroke="#d0d7de"/>',
        text(24, 31, "Error of one converted tone, by frequency (dB)", "title"),
        text(24, 51, "Dashed line: the 180 dB the example filter is designed for. Grey band: where that filter fades out.", "note"),
    ]
    for i, (key, points) in enumerate(series.items()):
        parts += panel(TOP + i * (PANEL + GAP), key, points)
    for tick in (0, 0.5, 1, 1.5, 2):
        parts.append(line(x_at(tick), bottom, x_at(tick), bottom + 5, AXIS))
        parts.append(text(x_at(tick), bottom + 19, f"{tick:g}", "tick", "middle"))
    parts.append(text((LEFT + RIGHT) / 2, bottom + 41, "Tone frequency ÷ lower Nyquist frequency", "note", "middle"))
    parts.append("</svg>\n")

    TARGET.parent.mkdir(exist_ok=True)
    TARGET.write_text("\n".join(parts), encoding="utf-8", newline="\n")
    print(f"wrote {TARGET.relative_to(ROOT).as_posix()}")


if __name__ == "__main__":
    main()
