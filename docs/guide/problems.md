# When something goes wrong

If you have an open position with real money, use your broker's own app first. Fix FlintTrade afterwards.

## Installing and starting

| What you see | What it means | What to do |
|---|---|---|
| `cargo: command not found` | Rust isn't installed, or the terminal was open before you installed it | Install [Rust](https://rustup.rs), then open a new terminal |
| The build stops and names a library or a compiler | A build tool is missing | See the list for your system in [Your first day](first-day.md#1-install) |
| "No space left on device" during the build | A build needs about 20 GB free | Free some space and run the same command again |
| "The engine is not running" | FlintTrade was started without its other half | Quit it and start it with `cargo xtask run` |
| You closed the window and FlintTrade still runs | It stays in the system tray | Choose **Quit** from its tray icon |
| You forgot your password | It is only on this computer, so nobody can send you a new one | If you have a [backup](backup.md), it does not hold the password. **Settings**, **Delete everything** starts again, and needs your PIN |

## Prices and brokers

| What you see | What it means | What to do |
|---|---|---|
| A dash instead of a price | No live price is arriving | Connect a broker. Outside market hours this is normal |
| "No live price for this instrument is streaming. Nothing was sent." | Practice won't guess a price | Try during market hours, with your broker signed in |
| "The live price is more than 30 seconds old. Nothing was sent." | Prices have stopped | Check your internet and your broker sign-in |
| "Needs a fresh sign-in" beside an account | Your broker ended the sign-in, as it does each day | **Settings**, **Brokers**, **Sign in again** |
| Your broker says the address is not allowed | Your internet address changed, or was never registered | [Check your address](static-ip.md#check-it) |
| Your broker says too many requests | A limit on requests was reached | Wait a minute. Close other apps that use the same key |

## Orders and modes

| What you see | What it means | What to do |
|---|---|---|
| "Connect a broker in Brokers to open Practice." | Practice needs your broker's prices | [Connect a broker](first-day.md#3-connect-a-broker) |
| "No mode is in effect" | You haven't chosen one | Choose **Practice** from the Mode button at the top |
| A limit or stop order in Practice doesn't fill | No live price has reached it, or FlintTrade is closed | Keep FlintTrade running during market hours |
| An order is refused and names a limit | One of your own limits stopped it | Read it. Change the limit under **Settings**, **Risk and safety** only if you meant to |
| "Practice order status unknown" | FlintTrade got no clear answer | Look under **Orders** before you try again |
| "Live is locked in this version of FlintTrade." | Live is locked for everyone | Nothing. See [before you go Live](going-live.md) |
| "Decision model is down" | The model that checks an AI's orders doesn't answer | An AI can't open new trades until it does. Your own orders go on with a warning |

## Still stuck?

**Settings**, **Problem reports** writes a [short report with nothing about you](problem-reports.md) and sends it only if you agree.

Or search the [reported problems](https://github.com/churtlabs/FlintTrade/issues) and open a new one. Say what you did, what you expected and what you saw, with the exact words.

Issues are public. Never include an API key, access token, password, PIN, account number, order number or your internet address, and check your pictures for them too.
