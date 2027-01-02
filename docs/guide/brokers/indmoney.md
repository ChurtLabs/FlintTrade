# INDmoney

INDmoney's trading API is called INDstocks.

## Get a token

1. Sign in at [indstocks.com](https://www.indstocks.com) and open the [access tokens page](https://www.indstocks.com/app/api-trading/access-tokens).
2. Generate a token and copy it.
3. If you like, choose **Setup TOTP** on the same page. The secret is shown only once, and you have 5 minutes to confirm it.

## Connect it

In FlintTrade open **Settings**, **Brokers**, and choose **Connect** beside INDmoney. Choose **Access token** and paste it, or **PIN and one-time code** if you set up TOTP. FlintTrade does not keep the PIN.

## Costs

The API is free. Brokerage is ₹10 an order.

## Signing in

A token ends at 07:00 the next day. One made before 03:00 ends at 07:00 the same day. Making a new token ends the old one.

## For later, when Live is possible

- Set your primary and secondary address on the same page. You can change each once a calendar week.
- There is no test system, so every API order at INDmoney is real.
- The API has no MTF orders.

## Sources

- [Getting started](https://api-docs.indstocks.com/getting-started), [questions](https://api-docs.indstocks.com/faq) and [account pages](https://api-docs.indstocks.com/Users/)
