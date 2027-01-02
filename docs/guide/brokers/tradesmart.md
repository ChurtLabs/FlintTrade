# TradeSmart

You need a [fixed address](../static-ip.md) before you can make a key at TradeSmart.

## Make an API key

1. Sign in at [web.tradesmartonline.in](https://web.tradesmartonline.in/login).
2. Open the **Profile** menu at the top right, then **Tools**, then **API**.
3. Set up TOTP if it isn't on. API access needs it.
4. Under **Generate New API Key**, enter a name, your primary internet address and a redirect URL. Accept the terms after reading them, and generate the key.
5. Show the credentials and copy the App ID and secret.

You must sign in from that address. For the redirect URL use `http://127.0.0.1:5100/api/v1/native/oauth/callback`. It has to match exactly.

These steps come from another project's guide, because we found no public page by TradeSmart. The screens may look different.

## Connect it

In FlintTrade open **Settings**, **Brokers**, and choose **Connect** beside TradeSmart. Type the App ID as the API key, and the secret, then sign in on TradeSmart's page.

## Costs and signing in

The API is free at present. A sign-in ends at 06:00 the next day.

## Sources

- [OpenAlgo's guide to TradeSmart](https://docs.openalgo.in/connect-brokers/brokers/tradesmart)
