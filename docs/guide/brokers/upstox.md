# Upstox

You can't connect Upstox in FlintTrade yet. It is planned for the first release. You can get your key ready now.

## Make an API app

1. Sign in to Upstox. Choose the Upstox icon at the top left, then **My account**, then the **Profile** tab.
2. Under **Apps** choose **My apps**, then **New app**.
3. Fill in the form and choose **Continue**, then **Confirm plan**.
4. Open **My apps** again for the API key and secret.

The form asks for a redirect URL, the address Upstox sends you back to after signing in. It has to match FlintTrade's exactly. The [new app](../new-desk.md) uses `http://127.0.0.1:5100/api/v1/native/oauth/callback` today and shows it when you connect. Check it there before you save, because it can still change.

Upstox says one person may have only one active API app since 1 April 2026.

## Costs

The API is free and includes live prices. Upstox advertises ₹10 an order through the API until 31 December 2026. Its pages disagree on the details, so check your contract note.

## Signing in

A sign-in ends at 03:30 the next day, whatever time you signed in.

## For later, when Live is possible

- In **My apps** choose **Static IPs**. You can have a primary and a secondary address and change them once a week. A change ends your sign-in.
- Upstox's notice says an address can be linked to only one customer. Ask them before you plan to share one in a family.
- Commodity orders by API have been off since 1 April 2026. Upstox allows currency orders, but FlintTrade does not send them yet: how Upstox counts their quantity is not proven.

## Sources

- [How to create an API app](https://upstox.com/help-center/t-258159/)
- [When a token ends](https://upstox.com/developer/api-documentation/get-token/)
- [The algo trading circular](https://upstox.com/developer/api-documentation/announcements/algo-trading-circular)
- [Trading API prices](https://upstox.com/trading-api/)
