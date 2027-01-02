# Delta Exchange India

Delta Exchange India trades crypto futures and options. FlintTrade has them [in Practice](../tour.md#crypto), with pretend money and no account at Delta.

SEBI does not regulate crypto, and the share market's protections don't apply. Read the [crypto lesson](../../learn/lessons/29-crypto-futures.md) first.

## Try the demo

Delta has a demo with pretend money at [demo.delta.exchange](https://demo.delta.exchange/app/login). It needs its own account, because your real sign-in doesn't work there. It runs only in a browser.

## Make an API key

1. Sign in, choose your profile icon, then **API Keys**.
2. Name the key, add your internet address, and choose **Trading**. A trading key needs an address, and it must be in India.
3. Choose **Create New Key** and copy the key and secret. The secret is shown only once.

Give the key only what it needs. It should never be able to withdraw money.

Keys for Delta Exchange India and for its global site are different. Use the India site.

## Connect it

In FlintTrade open **Settings**, **Brokers**, and choose **Connect** beside Delta Exchange. Type the key, the secret and the venue: `india_prod` for the India site, or `india_testnet` for its demo.

If your home address changes, orders fail with `ip_not_whitelisted_for_api_key`. You can edit the address on the same page.

## Sources

- [API documents](https://docs.delta.exchange/)
- [Getting started with the API](https://deltaexchangeindia.freshdesk.com/support/solutions/articles/80001174969-kickstarting-your-trading-journey-with-delta-india-apis)
- [Demo trading](https://deltaexchangeindia.freshdesk.com/support/solutions/articles/80001188998-demo-trading-on-delta-exchange-india-a-complete-guide)
