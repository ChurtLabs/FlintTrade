// The phone's positions screen in NSH, for the trial: one list of open
// positions with LTP and P&L, read live from the engine gateway's stream.
// The gateway sends prices and P&L as exact decimal strings; this screen
// only regroups their digits and adds the rupee sign. It places no orders.

import { mount, platform, signal, Text, View } from "nsh";
import { isAvailable as onDesktop, Window } from "nsh/desktop";

const C = { bg: "#060809", panel: "#111416", line: "#383838", ink: "#f2f5f7", ink2: "#989ea0", up: "#a6da74", down: "#fe5659" };

type Position = { symbol: string; qty: number; avg: string; ltp: string; pnl: string };
type Book = { positions: Position[]; total: string };

// The gateway's address. On the Android emulator the computer is 10.0.2.2;
// a real phone would use the engine's address on the home network.
const GATEWAY = platform.os === "android" ? "ws://10.0.2.2:7311/positions" : "ws://127.0.0.1:7311/positions";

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

function decimal(text: string): string {
  const negative = text.startsWith("-");
  const [whole, fraction] = (negative ? text.slice(1) : text).split(".");
  return `${negative ? "-" : ""}${group(whole)}${fraction !== undefined ? `.${fraction}` : ""}`;
}

// +₹1,234.50 / -₹1,234.50 / ₹0.00, as the desk writes P&L.
function rupees(text: string): { text: string; colour: string } {
  const negative = text.startsWith("-");
  const body = decimal(negative ? text.slice(1) : text);
  const zero = /^[0.]+$/.test(text.replace("-", ""));
  if (zero) return { text: `₹${body}`, colour: C.ink2 };
  return negative ? { text: `-₹${body}`, colour: C.down } : { text: `+₹${body}`, colour: C.up };
}

function App() {
  const book = signal<Book>({ positions: [], total: "0.00" });
  const status = signal("Connecting…");
  const socket = new WebSocket(GATEWAY);
  socket.onopen = () => status.set("Live");
  socket.onclose = () => status.set("Disconnected");
  socket.onerror = () => status.set("Cannot reach the engine");
  socket.onmessage = (event: { data: string }) => {
    const message = JSON.parse(event.data);
    if (!message.done) book.set(message as Book);
  };

  return (
    <View style={{ flex: 1, backgroundColor: C.bg, paddingTop: 48, paddingHorizontal: 16, gap: 12 }}>
      <View style={{ flexDirection: "row", alignItems: "center" }}>
        <Text style={{ flex: 1, fontSize: 22, fontWeight: "bold", color: C.ink }}>Positions</Text>
        <Text style={{ fontSize: 13, color: C.ink2 }}>{status()}</Text>
      </View>
      <View style={{ backgroundColor: C.panel, borderRadius: 12, paddingHorizontal: 12 }}>
        <Each of={book().positions} key="index">
          {(p) => {
            const pnl = () => rupees(p().pnl);
            return (
              <View style={{ paddingVertical: 10, borderBottomWidth: 1, borderColor: C.line, gap: 2 }}>
                <View style={{ flexDirection: "row" }}>
                  <Text style={{ flex: 1, fontSize: 15, color: C.ink }}>{p().symbol}</Text>
                  <Text style={{ fontSize: 15, fontWeight: "600", color: pnl().colour }}>{pnl().text}</Text>
                </View>
                <View style={{ flexDirection: "row" }}>
                  <Text style={{ flex: 1, fontSize: 12, color: C.ink2 }}>
                    Qty {p().qty} · Avg {decimal(p().avg)}
                  </Text>
                  <Text style={{ fontSize: 12, color: C.ink2 }}>LTP {decimal(p().ltp)}</Text>
                </View>
              </View>
            );
          }}
        </Each>
        <View style={{ flexDirection: "row", paddingVertical: 12 }}>
          <Text style={{ flex: 1, fontSize: 15, fontWeight: "bold", color: C.ink }}>Total</Text>
          <Text style={{ fontSize: 15, fontWeight: "bold", color: rupees(book().total).colour }}>{rupees(book().total).text}</Text>
        </View>
      </View>
      <Text style={{ fontSize: 12, color: C.ink2 }}>Read only. This screen cannot place orders.</Text>
    </View>
  );
}

// A phone shows the screen as the app's root; a desktop (for trying it on
// the computer) opens it in a phone-sized window.
mount(() =>
  onDesktop ? (
    <Window id="main" title="Positions" defaultSize={{ width: 390, height: 844 }}>
      {App}
    </Window>
  ) : (
    <App />
  ),
);
