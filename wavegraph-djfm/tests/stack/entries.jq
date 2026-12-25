# Stackgauge takes a raw ELF entry name but checks the demangled route.
# Let Rust change its crate hashes. Any missing or duplicate match fails
# here, and the TOML route must still resolve to the same entry address.
def entry($pattern):
  map(select(test($pattern))) |
  if length == 1 then .[0] else error("Expected one symbol matching " + $pattern) end;

[inputs] |
"service=" + entry("rticx_async_Service.*4poll"),
"decoder=" + entry("MpaFrameDecoder.*9init_with.*7decoder"),
"catalog=" + entry("7Catalog5start")
