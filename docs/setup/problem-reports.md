# Problem and crash reports

When FlintTrade crashes, or something goes wrong, it can write a short report
that says what failed and nothing about you.

**Nothing is sent unless you agree.** Reports go to a small page the project
runs, and only the project reads them. You can open one as a GitHub issue
instead. An issue is public and shows your GitHub name.

## What a report holds

- FlintTrade's version, your operating system and the kind of processor.
- For a crash: which program failed, and the file and line in our code.
- The part of the app you were in, and FlintTrade's error code.
- The broker's name and its error code.
- Whether it was Practice or Live.
- Your note, if you write one.
- A random report number. It is new for each report, so two reports cannot be
  linked to each other through it.

FlintTrade checks each of these against a list or a fixed form, and leaves out
what does not fit.

## What it never holds

Names, account numbers, keys, balances, orders, amounts, symbols, file paths,
your computer's name, chats with the AI and screenshots.

FlintTrade takes numbers, emails, links, file paths and keys out of your note,
then shows you the whole text before it goes. It cannot recognise a person's
name, so read the note first.

## Your choice

| Choice | What happens |
|---|---|
| Ask me each time | A report waits until you send or delete it. This is how FlintTrade starts. |
| Send without asking | Crash reports go by themselves. Anything you write still waits for you. |
| Never | FlintTrade writes no crash reports and deletes those that wait. |

You choose this, write a report and read the ones that wait in
**Settings > Problem reports**.

Reports are kept in `logs/problem-reports` in FlintTrade's settings folder:
`~/.config/FlintTrade` on Linux, `~/Library/Application Support/FlintTrade` on
macOS and `%APPDATA%\FlintTrade` on Windows. Backups leave them out.

A crash that ends the program at once, such as one inside a graphics driver,
leaves no report.

## After you send one

The page keeps the report's text and the date, and deletes both after 90 days.
It does not look at, keep or log who sent it. The page runs on Cloudflare,
which sees your internet address while it passes the report on, as it does for
any website it serves. Cloudflare's own database backup can hold a deleted
report for up to 30 more days.

For a security problem, use the private form in
[SECURITY.md](../../SECURITY.md) instead.
