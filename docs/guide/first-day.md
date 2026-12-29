# Your first day

Plan about an hour for steps 1 and 2, mostly waiting for downloads. You don't need a broker account until step 5.

## 1. Install

There is no installer to click yet. You need these tools first:

- Git
- Python 3.14 or newer
- Node.js 22.23.4 or newer
- `uv`, `pnpm` and Rust 1.101.0

The pages for [Windows](../setup/windows.md#source-development-advanced), [macOS](../setup/macos.md#source-development) and [Linux](../setup/linux.md#source-development) say how to get them. Then open a terminal and run these one at a time:

```
git clone https://github.com/churtlabs/FlintTrade.git
cd FlintTrade
uv sync
pnpm install
pnpm --filter @flinttrade/terminal build
python scripts/ft.py start
```

The first start builds part of the app and can take several minutes. When you see `FLINTTRADE_HOST_READY`, open `http://127.0.0.1:5100` in your browser. That address works only on your own computer.

If typing commands is new to you, waiting for the first release is a sensible choice.

## 2. Look around with sample data

On the welcome page choose **Try with example data**. The button at the top left, called the Mode chip, reads **Example**. All prices and positions are made up, nothing is sent anywhere, and you need no account.

Try one order:

1. Choose **Widgets**, then **Order Pad**.
2. Choose Buy, a quantity of 1, and **Example Buy**.
3. Read the review. It shows the symbol, side, type, product, quantity and estimated price. Read this box every time, with real money too.
4. Choose **Continue**. You see "Example order placed" and a number that starts with `SAMPLE-`.

The menu under **FlintTrade** at the top left opens the other parts of the app.

## 3. Make your account

This account is only on your computer. There is no FlintTrade account on the internet.

1. On the welcome page choose **Get Started**.
2. Choose a username and a strong password, and give an email address. Add a 6-digit PIN. The page calls it optional, but Live will need it.
3. Choose **Continue**, then **Open Practice desk**.

Write the password down somewhere safe. The "Forgot your password?" link sends an email, and that works only if you have [set up email](../setup/email.md) yourself.

The Mode chip now reads **Practice**. Prices show a dash because no broker is connected.

## 4. Start the decision model

FlintTrade checks each order with a small AI model on your computer. Until it runs, orders are refused with "Not placed. Decision model is down. Start it from Status."

It needs about 3.6 GB of downloads, once: 1.2 GB for its tools and 2.4 GB for the model. Open a second terminal in the FlintTrade folder and run:

```
uv run python -m flinttrade_core.laya_runtime install
```

When it finishes, choose the dot at the bottom right of the app to open **Status**, and choose **Start decision model**. The page shows the download. Wait until it says **Ready**.

## 5. Connect a broker

Practice uses pretend money at real prices, and the prices come from your broker. Today the app can connect Dhan and Kotak Neo. The guides for [Dhan](brokers/dhan.md) and [Kotak Neo](brokers/kotak-neo.md) say where to find each thing it asks for.

Go to **Settings**, then **Broker**, and scroll past the "Broker MCP assistants" boxes to **Connect a broker**. You can ignore those boxes. They are for connecting other AI apps to your broker, and orders sent that way do not pass FlintTrade's checks.

FlintTrade can only read your account. It can't send orders to your broker.

## 6. Try a Practice order

Do this between 09:15 and 15:30 on a trading day.

1. Open **Order Pad** and search for a share you know.
2. Choose Buy, Market, MIS and a quantity of 1.
3. Choose **Practice Buy**, read the review, and choose **Confirm simulation**.
4. Find it under **Orders** and **Positions**. Close it before the day ends.

A limit or stop order waits until a live price reaches it. FlintTrade has to be open for that, unless you turn on **Settings**, **Practice Mode**, **Server price feed for Practice**.

We checked steps 1 to 4 of this page in the running app. We could not check steps 5 and 6 with a real broker account.

You start with ₹10,00,000 of pretend money. Change it under **Settings**, **Practice Mode**, to the amount you would really use.

## Stopping and starting

Run `python scripts/ft.py stop` in the FlintTrade folder to stop it, and `python scripts/ft.py start` to start it again. Your settings stay in a folder named `.flinttrade` in your home folder on Linux. On macOS it is `Library/Application Support/flinttrade`, and on Windows `%APPDATA%\flinttrade`.

Next: [the lessons](../learn/README.md), then [before you go Live](going-live.md).
