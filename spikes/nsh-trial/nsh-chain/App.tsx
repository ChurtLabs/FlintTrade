// The desk's option chain in NSH (TSX on QuickJS, drawn by the host's
// native toolkit), for the trial. It reads the same tape as the GPUI
// harness and draws the same table: every strike, calls left and puts
// right, the at-the-money strike bold on a tinted row, in-the-money cells
// shaded, Geist Mono numbers and Barlow words, the desk's Matte colours.
//
// Prices stay the tape's decimal strings: they are only regrouped into
// Indian digits, never turned into numbers. IV and delta are ratios and
// open interest a whole count, so those are plain numbers.
//
// Once a second a line goes to the console with the updates, how many were
// merged before a frame showed them, and the time from arrival to the next
// display frame. The runtime's own `--fps` lines give frame costs.

import { mount, signal, Text, View } from "nsh";
import { Window } from "nsh/desktop";
import Barlow from "./fonts/Barlow-Regular.ttf";
import "./fonts/Barlow-SemiBold.ttf";
import "./fonts/Barlow-Bold.ttf";
import GeistMono from "./fonts/GeistMono-Regular.ttf";
import "./fonts/GeistMono-Bold.ttf";

const C = {
  base: "#060809",
  base3: "#252525",
  ink: "#f2f5f7",
  ink2: "#989ea0",
  line: "#383838",
  accent: "#04b488",
  up: "#a6da74",
  down: "#fe5659",
  itm: "#25252580", // base_3 at 50%
  atm: "#04b4881f", // accent at 12%
};
const COL_W = 76;
const STRIKE_W = 84;

type Side = { ltp: string; iv: number; d: number; oi: number };
type Row = { k: string; c: Side; p: Side };
type Chain = { future: string; atm: string; rows: Row[]; seq: number; phase: string };

// Indian grouping of a whole-number string: 1234567 -> 12,34,567.
function group(whole: string): string {
  if (whole.length <= 3) return whole;
  const last = whole.slice(-3);
  let rest = whole.slice(0, -3);
  const parts: string[] = [];
  while (rest.length > 2) {
    parts.unshift(rest.slice(-2));
    rest = rest.slice(0, -2);
  }
  if (rest) parts.unshift(rest);
  return `${parts.join(",")},${last}`;
}

// A decimal string, regrouped, never parsed into a float.
function decimal(text: string): string {
  const negative = text.startsWith("-");
  const body = negative ? text.slice(1) : text;
  const [whole, fraction] = body.split(".");
  return `${negative ? "-" : ""}${group(whole)}${fraction !== undefined ? `.${fraction}` : ""}`;
}

// Open interest: grouped below a lakh, else lakh or crore at one place.
function oi(units: number): string {
  if (units < 100_000) return group(String(units));
  if (units < 10_000_000) return `${decimal((units / 100_000).toFixed(1))} L`;
  return `${decimal((units / 10_000_000).toFixed(1))} Cr`;
}

// The decimal value of a strike or the future, for the in-the-money test:
// both are tick-exact, so comparing paise as integers is exact.
function paise(text: string): number {
  const [whole, fraction = ""] = text.split(".");
  return Number(whole) * 100 + Number((fraction + "00").slice(0, 2));
}

function Cell(props: { text: string; shade: boolean; bold?: boolean }) {
  return (
    <View
      style={{
        width: COL_W,
        paddingHorizontal: 4,
        backgroundColor: props.shade ? C.itm : undefined,
      }}
    >
      <Text
        style={{
          fontFamily: GeistMono,
          fontSize: 14,
          fontWeight: props.bold ? "600" : "400",
          color: C.ink,
          textAlign: "right",
        }}
      >
        {props.text}
      </Text>
    </View>
  );
}

function Head(props: { text: string; width?: number; center?: boolean }) {
  return (
    <View style={{ width: props.width ?? COL_W, paddingHorizontal: 4 }}>
      <Text style={{ fontSize: 12, color: C.ink2, textAlign: props.center ? "center" : "right" }}>{props.text}</Text>
    </View>
  );
}

const NAMES = ["OI", "IV", "Delta", "LTP"];

function App() {
  const chain = signal<Chain>({ future: "0", atm: "0", rows: [], seq: 0, phase: "" });

  // Arrival times of updates the screen hasn't shown yet, and this second's tally.
  let pending: number[] = [];
  let second = { updates: 0, merged: 0, latency: [] as number[] };
  let started = performance.now();
  const spread = (xs: number[]) => {
    if (!xs.length) return "-";
    // mean/p50/p95/max, as the runtime's own lines write their spreads.
    xs.sort((a, b) => a - b);
    const n = xs.length;
    const mean = xs.reduce((a, b) => a + b, 0) / n;
    const p = (i: number) => xs[Math.min(i, n - 1)].toFixed(2);
    return `${mean.toFixed(2)}/${p(Math.floor(n / 2))}/${p(Math.floor((n * 95) / 100))}/${xs[n - 1].toFixed(2)}`;
  };
  const frame = (now: number) => {
    if (pending.length) {
      second.merged += pending.length - 1;
      for (const at of pending) second.latency.push(now - at);
      pending = [];
    }
    if (now - started >= 1000) {
      console.log(
        `nsh-trial::lat phase=${chain().phase} updates=${second.updates} merged=${second.merged} latency=${spread(second.latency)}`,
      );
      second = { updates: 0, merged: 0, latency: [] };
      started = now;
    }
  };

  const socket = new WebSocket("ws://127.0.0.1:7311/chain");
  socket.onmessage = (event: { data: string }) => {
    const message = JSON.parse(event.data);
    if (message.done) {
      console.log("done");
      socket.close();
      setTimeout(() => process.exit(0), 50);
      return;
    }
    if (message.phase !== chain().phase) console.log(`phase ${message.phase}`);
    const arrived = performance.now();
    if (!pending.length) requestAnimationFrame(() => frame(performance.now()));
    pending.push(arrived);
    second.updates += 1;
    chain.set(message as Chain);
  };
  socket.onerror = () => console.log("cannot connect to the tape");

  const side = (row: () => Row, call: boolean) => {
    const s = () => (call ? row().c : row().p);
    const itm = () => {
      const k = paise(row().k);
      const f = paise(chain().future);
      return call ? k < f : k > f;
    };
    const cells = [
      <Cell text={oi(s().oi)} shade={itm()} />,
      <Cell text={`${(s().iv * 100).toFixed(1)}%`} shade={itm()} />,
      <Cell text={s().d.toFixed(2)} shade={itm()} />,
      <Cell text={decimal(s().ltp)} shade={itm()} bold />,
    ];
    return call ? cells : cells.reverse();
  };

  return (
    <View style={{ flex: 1, backgroundColor: C.base, padding: 8 }}>
      <View style={{ flexDirection: "row", gap: 16, paddingBottom: 8 }}>
        <Text style={{ fontFamily: Barlow, fontSize: 16, color: C.ink }}>NIFTY FUT {decimal(chain().future)}</Text>
        <Text style={{ fontFamily: Barlow, fontSize: 16, color: C.ink }}>
          #{chain().seq} {chain().phase}
        </Text>
      </View>
      <View style={{ flexDirection: "row" }}>
        <Text style={{ width: COL_W * 4, fontFamily: Barlow, fontSize: 12, fontWeight: "600", color: C.up, textAlign: "center" }}>
          Calls (CE)
        </Text>
        <View style={{ width: STRIKE_W }} />
        <Text style={{ width: COL_W * 4, fontFamily: Barlow, fontSize: 12, fontWeight: "600", color: C.down, textAlign: "center" }}>
          Puts (PE)
        </Text>
      </View>
      <View style={{ flexDirection: "row", paddingVertical: 4, borderBottomWidth: 1, borderColor: C.line }}>
        {NAMES.map((n) => (
          <Head text={n} />
        ))}
        <Head text="Strike" width={STRIKE_W} center />
        {[...NAMES].reverse().map((n) => (
          <Head text={n} />
        ))}
      </View>
      <Each of={chain().rows} key="index">
        {(row) => {
          const atm = () => row().k === chain().atm;
          return (
            <View
              style={{
                flexDirection: "row",
                paddingVertical: 2,
                borderBottomWidth: 1,
                borderColor: C.line,
                backgroundColor: atm() ? C.atm : undefined,
              }}
            >
              {side(row, true)}
              <View style={{ width: STRIKE_W }}>
                <Text
                  style={{
                    fontFamily: GeistMono,
                    fontSize: 14,
                    fontWeight: atm() ? "700" : "400",
                    color: atm() ? C.accent : C.ink,
                    textAlign: "center",
                  }}
                >
                  {decimal(row().k)}
                </Text>
              </View>
              {side(row, false)}
            </View>
          );
        }}
      </Each>
    </View>
  );
}

mount(() => (
  <Window id="main" title="Option chain (NSH)" defaultSize={{ width: 780, height: 1040 }}>
    {App}
  </Window>
));
