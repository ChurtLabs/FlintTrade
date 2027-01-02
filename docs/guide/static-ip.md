# A fixed internet address (static IP)

Your broker accepts orders from an app only if they come from an internet address you have registered. Most home connections get a new address from time to time, and then orders fail. A static IP doesn't change.

You need it for Live orders. You don't need it to look around, to read your account or to use Practice. Kotak Neo is a little different: you must sign in from the registered address if you will send orders.

## Get one

Ask your internet provider for a static IPv4 address. Things to ask:

- Can my home plan have one, or do I need a business plan?
- What does it cost to set up and each month? Prices we saw online ran from about ₹200 to ₹600 a month, but they were estimates by sellers, so go by your provider's quote.
- Is it a public address of my own, and not shared with other customers?

A mobile hotspot almost never has one. Don't pay for a shared "trading IP" from a stranger. Whoever controls that address can see where your orders come from, and others may be using it.

## Check it

On the computer that will run FlintTrade, open [https://api.ipify.org](https://api.ipify.org). It shows the address your broker will see. Restart the router and look again. If the number is the same after a day or two, it is fixed. Turn off any VPN first.

FlintTrade can do this check too, under **Settings**, **Brokers**, **Registered internet address**. Type in what you registered, and it says whether your address is still the same. It asks that same website, and only when you press the button.

## Register it

You do this at your broker, on its API page. Your [broker's guide](brokers/README.md) says where. Most brokers let you add a second address as a backup.

- You can usually change it only once in a calendar week. Check each digit before you save.
- At some brokers a change ends your sign-in, so sign in again afterwards.
- An address belongs to one client. Some brokers let close family share one: you, your spouse, and dependent children and parents. Ask yours.

Treat the address as private. Don't post it in a public place or in a problem report.
