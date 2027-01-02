# Your first day

Plan about an hour, mostly waiting for the first build. You don't need a broker account until step 3.

## 1. Install

There is no installer to click yet, so FlintTrade is built on your computer. If typing commands is new to you, waiting for the first release is a sensible choice.

Install [Git](https://git-scm.com) and [Rust](https://rustup.rs). You also need a C++ compiler:

- **Windows:** the Visual Studio Build Tools, which the Rust installer offers.
- **macOS:** run `xcode-select --install`.
- **Linux:** your system's build tools, and the window libraries. On Ubuntu and Debian:

  ```
  sudo apt install build-essential cmake pkg-config libxkbcommon-dev libxkbcommon-x11-dev libwayland-dev libvulkan-dev libx11-xcb-dev libxcb-xkb-dev libssl-dev libzstd-dev libfontconfig-dev libfreetype-dev
  ```

Then run these one at a time:

```
git clone https://github.com/churtlabs/FlintTrade.git
cd FlintTrade
cargo xtask run
```

The first build downloads the right Rust version and can take half an hour or more. Later starts are quick. FlintTrade opens when it is done.

To start it again, run `cargo xtask run` in the same folder. To quit, use the icon in your system tray. Closing the window leaves FlintTrade running there.

## 2. Set up

FlintTrade asks a few things the first time:

1. **What trading risks.** Read it.
2. **Your account.** A name, an email address, a password and a 6-digit PIN. The account is only on this computer. There is no FlintTrade account on the internet, so nobody can reset a password you lose. Write it down somewhere safe.
3. **How you trade.** Your answers choose the screen you start with. You can change everything later.
4. **Your broker.** You can leave this for later.
5. **Your limits.** These are on from the start, such as the day's loss that stops new trades. You can change them with your PIN.
6. **What is ready,** and what still needs something.

Without a broker you can open **Learn** and the settings. Prices stay empty, because FlintTrade never makes any up.

## 3. Connect a broker

Practice uses pretend money at real prices, and the prices come from your broker. Your [broker's page](brokers/README.md) says what to get ready.

Open **Settings**, then **Brokers**, and choose **Connect** beside your broker. Connecting does not turn on Live.

None of these sign-ins has been tried with a real account yet. If yours fails, [tell us](problems.md#still-stuck).

## 4. Try a Practice order

Do this between 09:15 and 15:30 on a trading day.

1. Choose **Practice** from the Mode button at the top.
2. Pick an instrument, and a quantity of one lot or one share.
3. Read the order before you send it. Do that every time, with real money too.
4. Find it under **Orders** and **Positions**, and close it before the day ends.

You start with ₹10,00,000 of pretend money. Change it under **Settings**, **Practice**, to the amount you would really use.

Three things to know:

- A limit or stop order waits until a live price reaches it. FlintTrade must be running for that.
- Intraday (MIS) positions are closed for you: shares at 15:20, futures and options at 15:25, commodities at 23:25.
- Practice fills are kinder than real ones. A real order can fill at a worse price, or not at all.

## 5. Connect an AI, if you want one

You don't need AI to trade yourself. AI can look at your journal, write a morning brief, or trade in Practice by itself.

Under **Settings**, **AI models**, connect [Unsloth Studio](https://unsloth.ai) on your own computer, or a provider with your own key. FlintTrade shows what would be sent before it is sent. An AI's own orders are also checked by a second model, which needs Unsloth Studio.

Next: [a look around](tour.md), then [the lessons](../learn/README.md).
