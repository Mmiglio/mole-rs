# mole

A terminal spy on any Prometheus exporter. It scrapes `/metrics` itself, or asks a
Prometheus server for the same series, and plots them live.

```
mole --target 127.0.0.1:9464 --target 127.0.0.1:9465
mole --prometheus http://localhost:9090 --select '{__name__=~"feroce_.*"}'
```

`q` quit · `tab` pane · `up/down` select · `enter` pin a series · `esc` back to the total

| | |
|---|---|
| `--target <host:port>` | an exporter to scrape. Repeat for several; an `instance` label keeps them apart |
| `--prometheus <url> --select <selector>` | a Prometheus server instead. An exporter answers 404 here |
| `--path` | what to scrape, default `/metrics` |
| `--interval` | seconds between polls, default 0.25 |
| `--window` | seconds the chart spans, default 60 |

## What it assumes

Only the Prometheus conventions. A counter is drawn as its per-second change, a gauge
as itself, and the unit is the last word of the name, so `feroce_bytes_total` reads in
bytes/s. A `bytes` counter also prints Gbit/s, an `_ns` counter a duty cycle, and a
gauge `X` beside `X_expected` becomes a health light.
