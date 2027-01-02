# Security policy

## Report a problem

Report it in private: [open a private security advisory](https://github.com/churtlabs/FlintTrade/security/advisories/new). We look into it and fix it in private, then publish the advisory with the fix.

If you can't use that, open an issue titled `[SECURITY]` with no detail in it, and ask us to contact you.

Include:

- what is wrong, and in which part;
- steps to show it, as short as you can make them;
- the version and the operating system;
- whether it needs a sign-in, and which mode, Practice or Live;
- logs or pictures, with keys, account numbers and order numbers removed.

## When you hear from us

| Step | Within |
|---|---|
| We confirm we have your report | 7 days |
| We say whether we accept it, or need more | 14 days |
| A fix, or news of one | 30 days |
| The report is made public | 90 days at most from when it is confirmed |

If you hear nothing in that time, open a second advisory that names the first.

## Versions

FlintTrade has no release yet. Fixes go to `main`, and later to the newest release.

## In scope

Everything in this repository. We care most about the order path, the limits and the kill switch, sign-in and sessions, stored broker keys, the updater, remote access, and the sandbox for strategy code.

Not in scope:

- faults in someone else's package, unless FlintTrade uses it in an unsafe way. Report those to its authors;
- a set-up that goes against these documents, such as putting the engine on the open internet;
- changed copies of FlintTrade.

## Credit

We name you in the [changelog](CHANGELOG.md) if you want that. Tell us if you would rather stay unnamed.

## Safe harbour

We take no legal action against anyone who reports in private as above, acts in good faith, avoids harm to other people's privacy, data and service, and gives us reasonable time before speaking in public.

Earlier advisories: [GitHub Security Advisories](https://github.com/churtlabs/FlintTrade/security/advisories).
