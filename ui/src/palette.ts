// Reads a colour of the theme in use as `#rrggbb`, for parts that cannot use CSS variables.
let probe: HTMLSpanElement | undefined;
let canvas: CanvasRenderingContext2D | null | undefined;

/** `name` is a custom property such as `--bad`. The value may be any CSS colour, even a mix. */
export function themeColour(name: string, fallback = "#808080"): string {
  probe ??= Object.assign(document.createElement("span"), { hidden: true });
  if (!probe.isConnected) document.documentElement.append(probe);
  probe.style.color = `var(${name})`;
  const resolved = getComputedStyle(probe).color;
  canvas ??= Object.assign(document.createElement("canvas"), { width: 1, height: 1 }).getContext("2d", {
    willReadFrequently: true,
  });
  if (!canvas || !resolved) return fallback;
  canvas.clearRect(0, 0, 1, 1);
  canvas.fillStyle = "#808080";
  canvas.fillStyle = resolved;
  canvas.fillRect(0, 0, 1, 1);
  const [r = 128, g = 128, b = 128] = canvas.getImageData(0, 0, 1, 1).data;
  return `#${[r, g, b].map((part) => part.toString(16).padStart(2, "0")).join("")}`;
}

/** Mixes two `#rrggbb` colours; `amount` of `towards`. */
export function mixColour(from: string, towards: string, amount: number): string {
  const part = (hex: string, at: number) => Number.parseInt(hex.slice(1 + at * 2, 3 + at * 2), 16);
  return `#${[0, 1, 2]
    .map((at) => Math.round(part(from, at) * (1 - amount) + part(towards, at) * amount).toString(16).padStart(2, "0"))
    .join("")}`;
}
