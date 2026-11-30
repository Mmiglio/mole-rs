# mole

A terminal spy on any Prometheus exporter. It scrapes `/metrics` itself, or asks a
Prometheus server for the same series, and plots them live.

```
mole --target 127.0.0.1:9464 --target 127.0.0.1:9465
mole --prometheus http://localhost:9090 --select '{__name__=~"feroce_.*"}'
```

`q` quit · `/` filter the metric list · `g` group the chart · `tab` pane · `up/down` select ·
`enter` pin a series · `esc` back to the total

`g` takes a comma separated list of terms, each a label key or `key=~regex`, and draws one
line per group: `instance, name=~(puppi-core\d)`. A regex with a capture group groups by the
capture, and a series no term matches is left out.

| | |
|---|---|
| `--target <host:port>` | an exporter to scrape, repeat for several |
| `--prometheus <url> --select <selector>` | a Prometheus server instead. An exporter answers 404 here |
| `--path` | what to scrape, default `/metrics` |
| `--interval` | seconds between polls, default 0.25 |
| `--window` | seconds the chart spans, default 60 |

![](imgs/mole-example.png)

## What it assumes

Nothing about the actual app. A counter is drawn as its per-second change, a gauge as itself,
and the unit is the last word of the name once `_total` and `_per_second` are off. Bytes
going somewhere are read in bits, so `node_network_receive_bytes_total` draws bit/s with the
byte rate beside it, while its running total and a byte quantity like
`node_memory_MemFree_bytes` stay in bytes.
Anything per second in `seconds` or `ns` prints a duty cycle, and a gauge `X` beside
`X_expected` becomes a health light.
