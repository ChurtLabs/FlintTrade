---
title: Rules for orders sent by an app
for: all
minutes: 4
checked: 2026-12-28
---

When software sends an order to your broker, it uses the broker's API. SEBI, the exchanges and the brokers have rules for this. They apply to you, as the owner of the account.

- Your own key. You make the API key in your own broker account. Never give it to anyone or type it into a website you don't trust.
- A fixed internet address. Orders are accepted only from an address that you have registered with the broker. Most home connections change their address, so you may have to ask your internet provider for a static IP.
- Signing in. You sign in to the broker again for each trading day.
- Speed. You may send up to 10 orders a second to an exchange. Faster needs registration.
- No market orders from algos. Apps send limit orders instead.
- A signed paper. Since 20 November 2026, a client who sends orders by API must sign an undertaking with the broker. It says that the client is "developing our own algos using programming knowledge". Read the whole paper before you sign. FlintTrade can't tell you whether it fits you. Ask your broker if you are unsure.

Losses caused by your own algo's logic are outside the exchange's complaints process.

These rules change often. When this lesson and your broker disagree, follow your broker.

## Try it

Ask your internet provider two questions: "Can I have a static IPv4 address?" and "What does it cost a month?" Practice doesn't need one, so you can learn while you wait.

## Sources

- [Upstox on the algo trading circular](https://upstox.com/developer/api-documentation/announcements/algo-trading-circular)
- [A summary of NSE's circular of 20 November 2026](https://www.finnovate.in/learn/blog/tech-savvy-loophole-retail-algo-trading-nse)
