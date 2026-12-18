### GPUI (GPUI Kit 0.13, Linux)

- First frame: 212 ms after the process started
- Window shown (ms): 222
- Peak memory (MB): 175
- Size (MB): 39.7

| Phase | Frames/s | Frame cost p50 / worst p95 (ms) | Frame gap p50 / worst p95 (ms) | Late frames | Updates | Merged | Arrival to frame p50 / worst p95 (ms) | Memory (MB) |
|---|---|---|---|---|---|---|---|---|
| warm | 5 | 3.95 / 10.68 | 252.42 / 260.75 | 94% | 16 | 1 | 14.08 / 266.66 | 174 |
| steady | 5 | 3.27 / 7.15 | 254.71 / 258.18 | 100% | 81 | 0 | 12.18 / 20.19 | 174 |
| burst | 21 | 3.85 / 7.79 | 48.00 / 254.86 | 100% | 970 | 562 | 30.98 / 52.43 | 175 |
| tail | 5 | 3.10 / 4.74 | 254.55 / 257.65 | 100% | 50 | 20 | 13.91 / 51.46 | 174 |

