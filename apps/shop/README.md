Alder & Spindle is a shop with a home page, paginated collections, search, product pages and a cart over declared sources with invented replies, exercised on `CoreEngine` by `cargo test --offline -p exact-core-engine` and `cargo test --offline -p exact-android --test apps`.

On the Search tab, enter an item code such as `jkt-12` and submit it. The
[app-owned input](modules/item-entry/) emits the text. The [item-code
service](modules/item-code/) normalizes it to `JKT-12` before the screen
searches. See [building an app-owned module](../../modules/AUTHORING.md).
