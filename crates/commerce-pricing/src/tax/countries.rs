//! The fixed country lists: the assigned ISO 3166-1 alpha-2 codes and the member states
//! of the EU. Both change only with a release of this crate.

use super::place::Country;

/// Every officially assigned ISO 3166-1 alpha-2 code, sorted. User-assigned codes (`XK`)
/// and exceptional reservations (`UK`, `EL`, `EU`) are not assigned countries.
pub(super) const ASSIGNED: [&str; 249] = [
    "AD", "AE", "AF", "AG", "AI", "AL", "AM", "AO", "AQ", "AR", "AS", "AT", "AU", "AW", "AX", "AZ",
    "BA", "BB", "BD", "BE", "BF", "BG", "BH", "BI", "BJ", "BL", "BM", "BN", "BO", "BQ", "BR", "BS",
    "BT", "BV", "BW", "BY", "BZ", "CA", "CC", "CD", "CF", "CG", "CH", "CI", "CK", "CL", "CM", "CN",
    "CO", "CR", "CU", "CV", "CW", "CX", "CY", "CZ", "DE", "DJ", "DK", "DM", "DO", "DZ", "EC", "EE",
    "EG", "EH", "ER", "ES", "ET", "FI", "FJ", "FK", "FM", "FO", "FR", "GA", "GB", "GD", "GE", "GF",
    "GG", "GH", "GI", "GL", "GM", "GN", "GP", "GQ", "GR", "GS", "GT", "GU", "GW", "GY", "HK", "HM",
    "HN", "HR", "HT", "HU", "ID", "IE", "IL", "IM", "IN", "IO", "IQ", "IR", "IS", "IT", "JE", "JM",
    "JO", "JP", "KE", "KG", "KH", "KI", "KM", "KN", "KP", "KR", "KW", "KY", "KZ", "LA", "LB", "LC",
    "LI", "LK", "LR", "LS", "LT", "LU", "LV", "LY", "MA", "MC", "MD", "ME", "MF", "MG", "MH", "MK",
    "ML", "MM", "MN", "MO", "MP", "MQ", "MR", "MS", "MT", "MU", "MV", "MW", "MX", "MY", "MZ", "NA",
    "NC", "NE", "NF", "NG", "NI", "NL", "NO", "NP", "NR", "NU", "NZ", "OM", "PA", "PE", "PF", "PG",
    "PH", "PK", "PL", "PM", "PN", "PR", "PS", "PT", "PW", "PY", "QA", "RE", "RO", "RS", "RU", "RW",
    "SA", "SB", "SC", "SD", "SE", "SG", "SH", "SI", "SJ", "SK", "SL", "SM", "SN", "SO", "SR", "SS",
    "ST", "SV", "SX", "SY", "SZ", "TC", "TD", "TF", "TG", "TH", "TJ", "TK", "TL", "TM", "TN", "TO",
    "TR", "TT", "TV", "TW", "TZ", "UA", "UG", "UM", "US", "UY", "UZ", "VA", "VC", "VE", "VG", "VI",
    "VN", "VU", "WF", "WS", "YE", "YT", "ZA", "ZM", "ZW",
];

/// The 27 member states of the EU, between which reverse charge applies. Greece is `GR`,
/// its ISO code, not the `EL` of EU VAT numbers.
pub const EU_MEMBER_STATES: [Country; 27] = [
    Country("AT"),
    Country("BE"),
    Country("BG"),
    Country("CY"),
    Country("CZ"),
    Country("DE"),
    Country("DK"),
    Country("EE"),
    Country("ES"),
    Country("FI"),
    Country("FR"),
    Country("GR"),
    Country("HR"),
    Country("HU"),
    Country("IE"),
    Country("IT"),
    Country("LT"),
    Country("LU"),
    Country("LV"),
    Country("MT"),
    Country("NL"),
    Country("PL"),
    Country("PT"),
    Country("RO"),
    Country("SE"),
    Country("SI"),
    Country("SK"),
];

/// The assigned alpha-2 code equal to `code`, or `None` when `code` is not one.
pub(super) fn assigned(code: &str) -> Option<&'static str> {
    ASSIGNED
        .binary_search(&code)
        .ok()
        .map(|index| ASSIGNED[index])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_lists_are_sorted_without_duplicates() {
        assert!(ASSIGNED.windows(2).all(|pair| pair[0] < pair[1]));
        assert!(EU_MEMBER_STATES.windows(2).all(|pair| pair[0] < pair[1]));
    }

    #[test]
    fn every_member_state_is_an_assigned_country() {
        assert!(
            EU_MEMBER_STATES
                .iter()
                .all(|state| assigned(state.0).is_some())
        );
    }
}
