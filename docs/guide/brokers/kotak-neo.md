# Kotak Neo

Kotak Neo signs you in with your PIN and a code from an authenticator app.

## Get your details

In the Kotak Neo app:

1. Go to **More**, then **Trade API**.
2. Choose **Create New Application**. Copy the API access token. Kotak also calls it the consumer key.
3. On the same page register for TOTP: confirm your mobile number, scan the code with an authenticator app, and enter the 6 digits it shows.

You also need your client code (UCC), your mobile number with the country code, and your MPIN.

## Connect it

1. In FlintTrade open **Settings**, **Brokers**, and choose **Connect** beside Kotak Neo.
2. Use your client code (UCC) as the account. Fill in the access token, your mobile number, your PIN and the 6-digit code. The code changes every 30 seconds, so type it last.

FlintTrade does not keep the PIN. Kotak doesn't say how long a sign-in lasts. If prices stop, sign in again.

## Costs

The API is free. Kotak advertises ₹0 brokerage on its trade-free plans. Check which plan you have.

## For later, when Live is possible

- On the **Trade API** page choose **Add IP**. You can have two addresses and change them once every 7 days.
- Sign in to the API from the same address that will send orders, or they fail.
- Up to 10 family members can share an address, through "Trade API family management".
- Commodity orders by API have been off since 1 April 2026.

## Sources

- [API registration](https://www.kotakneo.com/support/what-is-the-api-registration-process-in-the-new-version/)
- [TOTP registration](https://www.kotakneo.com/platform/kotak-neo-trade-api/totp-registration/)
- [Static IP details](https://www.kotakneo.com/platform/kotak-neo-trade-api/static-ip-details/)
