# TradeSmart

You can't connect TradeSmart in FlintTrade yet. It is planned for the first release.

## Make an API key

1. Sign in at [web.tradesmartonline.in](https://web.tradesmartonline.in/login).
2. Open the **Profile** menu at the top right, then **Tools**, then **API**.
3. Set up TOTP if it isn't on. API access needs it.
4. Under **Generate New API Key**, enter a name, your primary internet address and a redirect URL. Accept the terms after reading them, and generate the key.
5. Show the credentials and copy the App ID and secret.

You need a [fixed address](../static-ip.md) before you can make the key, and you must sign in from it. The redirect URL has to match FlintTrade's, so wait until the connection is ready and this page shows it.

These steps come from another project's guide, because we found no public page by TradeSmart. The screens may look different.

## Costs and signing in

The API is free at present. A sign-in ends at 06:00 the next day.

## Sources

- [OpenAlgo's guide to TradeSmart](https://docs.openalgo.in/connect-brokers/brokers/tradesmart)
