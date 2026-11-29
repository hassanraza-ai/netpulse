/** Mirror of netpulse-common/src/format.rs — keep both in sync. */
const UNITS = ["B", "KB", "MB", "GB", "TB"] as const;

function scale(value: number): [number, string] {
  let v = value;
  let unit = 0;
  while (v >= 1000 && unit < UNITS.length - 1) {
    v /= 1000;
    unit++;
  }
  return [v, UNITS[unit]];
}

function render(value: number, unit: string, suffix: string): string {
  if (unit === "B" && value < 10) return `${value.toFixed(1)} ${unit}${suffix}`;
  return `${value.toFixed(2)} ${unit}${suffix}`;
}

export function formatSpeed(bytesPerSec: number, bits: boolean): string {
  if (bytesPerSec <= 0) return bits ? "0 Kb/s" : "0 B/s";
  if (bits) {
    const [v, unit] = scale(bytesPerSec * 8);
    return render(v, unit.replace("B", "b"), "/s");
  }
  const [v, unit] = scale(bytesPerSec);
  return render(v, unit, "/s");
}

export function formatBytes(bytes: number): string {
  if (bytes === 0) return "0 B";
  const [v, unit] = scale(bytes);
  return render(v, unit, "");
}
