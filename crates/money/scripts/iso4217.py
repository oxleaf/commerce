import sys, xml.etree.ElementTree as ET
root = ET.parse(sys.argv[1]).getroot()
published = root.get("Pblshd")
seen = {}
for e in root.iter("CcyNtry"):
    code = (e.findtext("Ccy") or "").strip()
    units = (e.findtext("CcyMnrUnts") or "").strip()
    if not code or not units.isdigit():
        continue
    if code in seen and seen[code] != int(units):
        raise SystemExit(f"conflicting exponents for {code}")
    seen[code] = int(units)
for c in seen:
    assert len(c) == 3 and c.isascii() and c.isupper(), c
rows = "\n".join(f'    ("{c}", {seen[c]}),' for c in sorted(seen))
print(f"""//! The active ISO 4217 currency codes and their minor-unit exponents.
//!
//! Generated from the ISO 4217 maintenance agency's list one, published {published}
//! (`list-one.xml` of SIX Group). Codes without a minor unit (\"N.A.\", such as
//! precious metals and testing codes) are left out. Regenerate it when the list changes.

/// The table, sorted by code, so a lookup can binary search it.
pub(crate) const CURRENCIES: &[(&str, u8)] = &[
{rows}
];""")
print(len(seen), file=sys.stderr)
