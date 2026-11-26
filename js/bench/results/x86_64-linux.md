# Exact JS benchmarks

Median of 11 checked runs on x86_64 linux. Cold starts use a fresh realm. Warm runs reuse an initialized realm.

| J1 shapes | Cold ms | Warm ms | Dot products/s | Dictionary lookups | Shape walks | Mono hits | Poly hits |
|---:|---:|---:|---:|---:|---:|---:|---:|
| 1 | 7.265 | 7.215 | 1135460 | 0 | 0 | 24576 | 0 |
| 2 | 7.251 | 7.223 | 1134086 | 0 | 0 | 0 | 24576 |
| 4 | 7.321 | 7.269 | 1126971 | 0 | 0 | 0 | 24576 |

| J2 rows | JSON bytes | Bridge in ms | Bridge out ms | JSON encode ms | JSON decode ms | Cold bridge ms | Cold JSON ms | Warm bridge ms | Warm JSON ms | JSON/bridge | Seam visits | VM fuel |
|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|
| 512 | 130873 | 0.228 | 0.201 | 0.573 | 0.376 | 2.095 | 12.629 | 2.181 | 13.046 | 5.98× | 10754 | 211521 |
| 4096 | 1048576 | 1.177 | 1.634 | 4.599 | 2.941 | 16.810 | 132.177 | 17.146 | 139.218 | 8.12× | 86018 | 1687605 |

J2 8× input used 8.00× seam visits.

J3 JSON round trip, 1048576 bytes. Cold 36.033 ms, warm 35.884 ms, 29.2 MB/s of input.

J8 first answer, 74477 byte module. Cold evaluation 0.715 ms, launch snapshot 0.359 ms, 151721 raw snapshot bytes, 5 empty-realm charged bytes. Guarded host call and session read both discarded.

J7 Uint8Array checksum, 16 MiB. Cold 6546.428 ms, warm 6542.129 ms, 2.56 MB/s.
