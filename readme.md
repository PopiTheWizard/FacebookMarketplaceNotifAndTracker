## Facebook Marketplace Monitor (Rust GUI)

Desktop app built with Rust + `eframe` that:

- watches one or more Facebook Marketplace keywords
- checks results on a schedule (default: every 15 minutes)
- shows listing title, price, and link in the GUI
- sends desktop notifications for newly seen listings

## Features

- Multiple keywords (`bike, desk, macbook`, etc.)
- Configurable polling interval (1-720 minutes)
- "Scan now" button for immediate refresh
- Optional first-scan notification toggle
- Optional custom user-agent
- Optional cookie header input (usually needed for real Marketplace data)

## Run

```bash
cargo run
```

## How to Use

1. Enter keyword(s), separated by commas or new lines.
2. Keep interval at 15 minutes or choose your own value.
3. If results fail due to Facebook login redirects, paste your browser session cookies
   into the **Facebook cookie header** field (example: `c_user=...; xs=...;`).
4. Click **Start monitoring**.
5. New listings trigger desktop notifications and appear in the listing panel.

## Notes

- Facebook may change markup or rate-limit requests, which can break scraping.
- This tool is best-effort and depends on your account/session access.
- Use responsibly and follow Facebook Terms.
- On Linux, notifications use `notify-send` (`sudo apt install libnotify-bin`).
