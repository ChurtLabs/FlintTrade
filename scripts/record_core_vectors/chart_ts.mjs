// Runs today's TypeScript chart and link-bus helpers for the chart vector
// recorder (chart.py). Reads one JSON request on stdin and writes the
// answers as JSON on stdout. Node strips the TypeScript types itself, so the
// helpers run exactly as the terminal ships them.
//
//   {"drawings": [<stored text>...], "view_states": [<stored text>...],
//    "oi_bars": [{"latestTime", "totalCeOi", "totalPeOi"}...],
//    "instrument_contexts": [{"symbol", "exchange"}...],
//    "instruments_from_contexts": [<context>...]}

import { readFileSync } from "node:fs";
import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = resolve(dirname(fileURLToPath(import.meta.url)), "..", "..");
const charts = resolve(root, "packages/core/design-system/src/charts");
const drawings = await import(resolve(charts, "drawings.ts"));
const indicators = await import(resolve(charts, "indicators.ts"));
const contexts = await import(resolve(root, "packages/apps/terminal/src/services/fdc3/contexts.ts"));

const request = JSON.parse(readFileSync(0, "utf8"));

const answer = {
  drawings: (request.drawings ?? []).map((stored) =>
    JSON.parse(drawings.encodeFlintChartDrawings(drawings.parseFlintChartDrawings(stored))),
  ),
  view_states: (request.view_states ?? []).map((stored) => drawings.parseFlintChartViewState(stored)),
  oi_bars: (request.oi_bars ?? []).map((input) => indicators.createFlintChartOIProfileBarData(input)),
  instrument_contexts: (request.instrument_contexts ?? []).map((instrument) =>
    contexts.instrumentContext(instrument),
  ),
  instruments_from_contexts: (request.instruments_from_contexts ?? []).map((context) =>
    contexts.instrumentFromContext(context),
  ),
  constants: {
    drawings_version: drawings.FLINT_CHART_DRAWINGS_VERSION,
    view_state_storage_key: drawings.FLINT_CHART_VIEW_STATE_STORAGE_KEY,
    default_styles: Object.fromEntries(
      [
        "hline", "vline", "trendline", "ray", "extended_line", "parallel_channel", "fib",
        "fib_extension", "long_position", "short_position", "rect", "circle", "brush",
        "elliott_impulse", "elliott_correction", "measure", "text", "callout", "price_label",
      ].map((kind) => [kind, drawings.createFlintChartDefaultDrawingStyle(kind)]),
    ),
  },
};

process.stdout.write(JSON.stringify(answer));
