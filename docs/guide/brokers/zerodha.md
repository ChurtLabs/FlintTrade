# Zerodha

Zerodha calls its API Kite Connect.

## Make an API app

1. Sign up at [developers.kite.trade](https://developers.kite.trade/signup). This is separate from your Kite sign-in.
2. Choose a plan. See the costs below first.
3. Open **My Apps**, choose **Create New App**, and give a name, your Zerodha client ID and a redirect URL.
4. Copy the API key and secret.

For the redirect URL use `http://127.0.0.1:5100/api/v1/native/oauth/callback`. It has to match exactly, and FlintTrade shows it when you connect.

Make your own app. Zerodha says the secret must never be built into software, so FlintTrade can't supply one for you.

## Connect it

1. In FlintTrade open **Settings**, **Brokers**, and choose **Connect** beside Zerodha.
2. Type the API key and secret, and choose **Continue to the broker**.
3. Sign in on Kite's own page in your browser. FlintTrade never sees your Kite password.

## Costs

| Plan | Price | Live prices |
|---|---|---|
| Personal | Free | No |
| Connect | ₹500 a month for each API key | Yes, with history |

Practice needs live prices, so the free plan isn't enough for it.

## Signing in

A sign-in ends early the next morning, before the market opens.

## For later, when Live is possible

- In your developer account open **Profile** and add your address under **IP Whitelist**. You can have two and change them once a calendar week. A change works at once.
- You can share an address with your spouse, dependent children and dependent parents, through one developer account. Sharing it with anyone else can get the account suspended.

If a key leaks, open the app in **My Apps** and choose **Delete**. That ends the key at once.

## Sources

- [Signing up for Kite Connect](https://support.zerodha.com/category/trading-and-markets/general-kite/kite-api/articles/how-do-i-sign-up-for-kite-connect)
- [Static IP](https://support.zerodha.com/category/trading-and-markets/general-kite/kite-api/articles/static-ip)
- [Prices](https://zerodha.com/products/api)
