# When something goes wrong

If you have an open position with real money, use your broker's own app first. Fix FlintTrade afterwards.

## Installing and starting

| You see | What it means | What to do |
|---|---|---|
| `The verified Node install carries no Corepack JavaScript` | The one-line installer is broken for everyone | [Run it from source](first-day.md#1-install) |
| The address opens but there is no page, only text | The screens were not built | Run `pnpm --filter @flinttrade/terminal build`, then start again |
| The browser can't open 127.0.0.1:5100 | FlintTrade isn't running, or is still building | Look at the terminal window. Wait for `FLINTTRADE_HOST_READY` |
| "Forgot your password?" sends no email | FlintTrade has no mail service of its own | It works only after you [set up email](../setup/email.md) |

## The decision model

| You see | What it means | What to do |
|---|---|---|
| Not placed. Decision model is down. Start it from Status. | The order check isn't running, so orders are refused | Choose the dot at the bottom right, then **Start decision model** |
| Decision model failed to start | Its tools may not be installed | Run the [install command](first-day.md#4-start-the-decision-model), then start it again |
| Can't download the model | The 2.4 GB download was cut off | Check your connection and free space, then start it again |
| Can't verify the model, or Wrong model version | The files don't match what FlintTrade expects | Start it again. If it repeats, report it |
| Port 8000 in use | Another program uses the same port | Close that program, then start it again |
| Still loading | It is starting | Wait. Orders are refused until it is ready |

## Prices and brokers

| You see | What it means | What to do |
|---|---|---|
| A dash instead of a price, or Feed unknown | No live price is arriving | Connect a broker. Outside market hours this is normal |
| No live price for SBIN. Market orders need a live price from a connected broker. | Practice won't guess a price | Connect a broker, and try during market hours |
| Stale, with a time | The last price is that old | Don't trade on it. Check your internet and your broker sign-in |
| Broker: Unavailable | No broker is connected, or the sign-in ended | Sign in again under **Settings**, **Broker** |
| The broker can't be reconnected | FlintTrade doesn't offer that broker yet | Disconnect it, and see the [broker table](brokers/README.md) |
| Your broker says the address is not allowed | Your internet address changed, or was never registered | [Check your address](static-ip.md#check-it) |
| Your broker says too many requests | A limit on requests was reached | Wait a minute. Close other apps that use the same key |

## Orders and modes

| You see | What it means | What to do |
|---|---|---|
| A limit or stop order in Practice doesn't fill | No live price has reached it, or FlintTrade is closed | Keep FlintTrade open during market hours, or turn on **Server price feed for Practice** under **Settings**, **Practice Mode** |
| The app says the market is shut on a trading day | FlintTrade could not read the holiday list | Check your internet connection and start FlintTrade again. If it repeats, report it |
| Mode: Unavailable | FlintTrade can't confirm which mode you are in | Sign in again. Orders stay blocked until then |
| Enrol 2FA and connect a broker | A reason why Live is locked | Live is locked for everyone today, even when you have done both |
| An exit is already pending | You already asked to close this position | Wait for it, or cancel it and try again |

## Still stuck?

Search the [reported problems](https://github.com/churtlabs/FlintTrade/issues), then open a new one. Say what you did, what you expected and what you saw, with the exact words.

Reports are public. Never include an API key, access token, password, PIN, account number, order number or your internet address, and check your pictures for them too.
