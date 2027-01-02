# Groww

Groww's API needs a paid subscription.

## Make an API key

1. Buy the Trading API subscription in Groww under your profile, **Trading APIs**.
2. Open the [API keys page](https://groww.in/trade-api/api-keys).
3. Choose **Generate API key**, name it, and copy the key and secret. Or open the list beside that button and choose **Generate TOTP token**, which works with an authenticator app.

A key and secret need your approval on that page every day. The TOTP way doesn't.

## Connect it

In FlintTrade open **Settings**, **Brokers**, and choose **Connect** beside Groww. Then choose one of:

- **API key and secret**, after you approve the key on Groww's page that day;
- **API key and one-time code**, with the code your authenticator app shows;
- **Access token**, made on the same Groww page.

## Costs

₹499 a month plus tax. Groww calls this an early price.

## Signing in

An access token ends at 06:00 each day.

## For later, when Live is possible

On the API keys page choose **Add static IP**, enter a primary and a backup address, and choose **Update**.

Groww's API doesn't take commodity orders, according to its main API page.

## Sources

- [Trade API](https://groww.in/trade-api) and [its documents](https://groww.in/trade-api/docs/curl)
- [Static IP setup](https://groww.in/blog/static-ip-api-trading-setup)
