# Dhan

Dhan has two ways in: an access token, or Dhan's own page.

## Get a token

1. Sign in at [web.dhan.co](https://web.dhan.co) and open **My Profile**.
2. Choose **Get Trading & Data APIs**. Some pages call it **Access DhanHQ APIs**.
3. Choose **Generate Access Token**, give it a name, and choose **Generate**.
4. Copy the token, and note your Dhan client ID.

## Connect it

1. In FlintTrade open **Settings**, **Brokers**, and choose **Connect** beside Dhan.
2. Choose **Access token**, and fill in your Dhan client ID and the token.

The token lasts 24 hours, so you repeat both parts each trading day.

To sign in on Dhan's page instead, make an app at Dhan with the redirect URL `http://127.0.0.1:5100/api/v1/native/oauth/callback`, then choose **Log in with Dhan** and type its API key and secret.

## Costs

The trading API is free. Live prices and history need the Data API, ₹499 a month plus tax, or ₹999 for the Pro plan. Without live prices, Practice has nothing to fill from.

## For later, when Live is possible

Add your internet address on the same Dhan page: scroll down and choose **Add IP**. For a family's accounts, Dhan asks for an email to apihelp@dhan.co from your registered address, with the other members in copy.

Dhan can also stop trading for the day at a loss you set. Set it at Dhan as well as in FlintTrade.

## Sources

- [How to generate an access token](https://dhan.co/support/platforms/dhanhq-api/how-do-i-generate-an-access-token-for-using-api/)
- [How long a token lasts](https://dhan.co/support/platforms/dhanhq-api/what-is-the-maximum-validity-of-an-api-access-token-in-dhan-apis/)
- [API plans](https://dhan.co/support/platforms/dhanhq-api/what-are-the-available-api-subscription-plans-and-how-can-i-subscribe-to-them/)
- [Adding a static IP](https://dhan.co/support/platforms/dhanhq-api/how-to-add-static-ip-on-dhan-for-placing-the-algo-order-s/) and [sharing it with family](https://dhan.co/support/platforms/dhanhq-api/how-can-i-request-static-ip-mapping-for-family-member-accounts/)
