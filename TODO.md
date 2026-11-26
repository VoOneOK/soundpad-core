# TODO

- The linker panics on a `Partial` with `head.len() > full_amount` (should be `Preloaded`) — degrade gracefully instead, or make the state unrepresentable in types.
