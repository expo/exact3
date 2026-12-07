# Debugging: repair a cart whose message is one step behind

You are given a cart that lets a person add tea and cake. Its message after
an add should say what was added and how many items the cart now holds, but
the program as given does not do that. Repair it so that:

- `add-tea` adds `Tea` (price 3) and `add-cake` adds `Cake` (price 5).
- `count` shows `<n> items`, the number of items in the cart.
- `message` shows `Added <name> (<n> items)`, with the count *after* the
  add; it is empty at first.
- `total` shows `Total: <sum of prices>`.
- `clear` empties the cart and shows `Cart cleared` in `message`.

The program you are given is `seed_broken`, in your surface.
