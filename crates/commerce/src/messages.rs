//! The message keys of commerce's `ValidationFailed` problems, with their English and Dutch texts.
//!
//! A problem carries the key; the admin shows the text in the user's language, and the CLI and MCP
//! return the key. Where a core key says the same (`validation.required`, `validation.intMin`,
//! `validation.duplicate`), an operation uses the core key instead of one of these.

use oxleaf::action::ExtensionBuilder;
use oxleaf::schema::Label;

/// The leaf's content type is not purchasable.
pub(crate) const LEAF_NOT_PURCHASABLE: &str = "commerce.leaf.not_purchasable";
/// The leaf is in the trash.
pub(crate) const LEAF_TRASHED: &str = "commerce.leaf.trashed";
/// A SKU that is not 1 to 64 characters of `[A-Za-z0-9._-]`.
pub(crate) const SKU_INVALID: &str = "commerce.sku.invalid";
/// A SKU that another variant has.
pub(crate) const SKU_TAKEN: &str = "commerce.sku.taken";
/// A handle that does not have the form of a handle.
pub(crate) const HANDLE_INVALID: &str = "commerce.handle.invalid";
/// A handle that another record of the same kind has.
pub(crate) const HANDLE_TAKEN: &str = "commerce.handle.taken";
/// An option that the leaf does not have.
pub(crate) const OPTION_UNKNOWN: &str = "commerce.option.unknown";
/// A value that the option does not have.
pub(crate) const OPTION_VALUE_UNKNOWN: &str = "commerce.option_value.unknown";
/// Another non-archived variant of the leaf has the same option values.
pub(crate) const VARIANT_DUPLICATE_COMBINATION: &str = "commerce.variant.duplicate_combination";
/// A status change of an archived variant, which only `UnarchiveVariant` may make.
pub(crate) const VARIANT_ARCHIVED: &str = "commerce.variant.archived";
/// A new order of variants that does not name every variant of the leaf exactly once.
pub(crate) const VARIANT_ORDER_INCOMPLETE: &str = "commerce.variant.order_incomplete";
/// A variant that does not exist.
pub(crate) const VARIANT_UNKNOWN: &str = "commerce.variant.unknown";
/// A customer group that does not exist.
pub(crate) const CUSTOMER_GROUP_UNKNOWN: &str = "commerce.customer_group.unknown";
/// A company that does not exist.
pub(crate) const COMPANY_UNKNOWN: &str = "commerce.company.unknown";
/// A market handle that the configuration does not have.
pub(crate) const MARKET_UNKNOWN: &str = "commerce.market.unknown";
/// A currency code that is not an active ISO 4217 code.
pub(crate) const CURRENCY_UNKNOWN: &str = "commerce.currency.unknown";
/// A currency that is not a currency of each of the list's markets.
pub(crate) const CURRENCY_NOT_IN_MARKET: &str = "commerce.currency.not_in_market";
/// A mode given for the list's base currency, which always has stored prices.
pub(crate) const CURRENCY_BASE_HAS_MODE: &str = "commerce.currency.base_has_mode";
/// A margin outside `-0.99` to `10`.
pub(crate) const MARGIN_RANGE: &str = "commerce.margin.range";
/// A margin for a currency whose mode is not `derived_margin`.
pub(crate) const MARGIN_NOT_ALLOWED: &str = "commerce.margin.not_allowed";
/// A rounding rule that is not valid.
pub(crate) const ROUNDING_INVALID: &str = "commerce.rounding.invalid";
/// A customer group or company that the list's kind does not take.
pub(crate) const PRICE_LIST_NOT_FOR_KIND: &str = "commerce.price_list.not_for_kind";
/// An `ends_at` that is not after `starts_at`.
pub(crate) const PRICE_LIST_ENDS_BEFORE_START: &str = "commerce.price_list.ends_before_start";
/// A variant with prices in a currency but no row with `min_quantity: 1`.
pub(crate) const PRICE_TIER_ONE_MISSING: &str = "commerce.price.tier_one_missing";
/// A price in a currency the list derives.
pub(crate) const PRICE_CURRENCY_DERIVED: &str = "commerce.price.currency_derived";
/// A price in a currency the list does not offer.
pub(crate) const PRICE_CURRENCY_NOT_OFFERED: &str = "commerce.price.currency_not_offered";
/// An exchange rate that is not a decimal above zero.
pub(crate) const RATE_INVALID: &str = "commerce.rate.invalid";
/// An exchange rate whose base and quote are the same currency.
pub(crate) const RATE_SAME_CURRENCY: &str = "commerce.rate.same_currency";
/// A variant's tax category that the configuration does not have.
pub(crate) const VARIANT_TAX_CATEGORY_UNKNOWN: &str = "commerce.variant.taxCategory.unknown";
/// A tax rate's category that the configuration does not have.
pub(crate) const TAX_RATE_CATEGORY_UNKNOWN: &str = "commerce.taxRate.category.unknown";
/// A tax rate whose period overlaps that of another rate of the same zone and category.
pub(crate) const TAX_RATE_OVERLAPS: &str = "commerce.taxRate.overlaps";
/// A tax rate whose `ends_at` is not after its `starts_at`.
pub(crate) const TAX_RATE_ENDS_BEFORE_START: &str = "commerce.taxRate.endsBeforeStart";
/// A zone member that another zone holds; the argument `zone` names that zone.
pub(crate) const TAX_ZONE_MEMBER_TAKEN: &str = "commerce.taxZone.member.taken";
/// No tax rate for a destination or the tax origin; the arguments `country`, `region` and
/// `category` name what was looked up.
pub(crate) const TAX_NO_RATE: &str = "commerce.tax.noRate";
/// Prices that include tax on a market without a tax origin.
pub(crate) const TAX_NO_ORIGIN: &str = "commerce.tax.noOrigin";

/// A shipping method's market that the configuration does not have.
pub(crate) const SHIPPING_METHOD_MARKET_UNKNOWN: &str = "commerce.shippingMethod.market.unknown";
/// A shipping method's country that is no country of its market.
pub(crate) const SHIPPING_METHOD_COUNTRY_NOT_IN_MARKET: &str =
    "commerce.shippingMethod.country.notInMarket";
/// A shipping method's currency that is no currency of its market.
pub(crate) const SHIPPING_METHOD_CURRENCY_NOT_IN_MARKET: &str =
    "commerce.shippingMethod.currency.notInMarket";
/// A currency's rates without a tier from 0 g.
pub(crate) const SHIPPING_METHOD_RATES_NO_BASE: &str = "commerce.shippingMethod.rates.noBase";
/// A shipping destination that is no country of the market.
pub(crate) const SHIPPING_COUNTRY_NOT_IN_MARKET: &str = "commerce.shipping.countryNotInMarket";
pub(crate) const CART_CURRENCY: &str = "commerce.cart.currencyNotInMarket";
pub(crate) const CART_UNAVAILABLE: &str = "commerce.cart.unavailable";
pub(crate) const CART_STOCK: &str = "commerce.cart.insufficientStock";
pub(crate) const CART_NO_PRICE: &str = "commerce.cart.noPrice";
pub(crate) const CART_METHOD: &str = "commerce.cart.shippingMethodUnavailable";

/// Every key with its English and Dutch text.
const MESSAGES: [(&str, &str, &str); 45] = [
    (
        CART_CURRENCY,
        "Choose a currency of this market.",
        "Kies een valuta van deze markt.",
    ),
    (
        CART_UNAVAILABLE,
        "This item is unavailable.",
        "Dit artikel is niet beschikbaar.",
    ),
    (
        CART_STOCK,
        "There are too few units in stock.",
        "Er zijn te weinig stuks op voorraad.",
    ),
    (
        CART_NO_PRICE,
        "This item has no price in this currency.",
        "Dit artikel heeft geen prijs in deze valuta.",
    ),
    (
        CART_METHOD,
        "Choose an available shipping method.",
        "Kies een beschikbare verzendmethode.",
    ),
    (
        LEAF_NOT_PURCHASABLE,
        "Products of this type cannot be sold.",
        "Producten van dit type kunnen niet worden verkocht.",
    ),
    (
        LEAF_TRASHED,
        "This product is in the trash.",
        "Dit product staat in de prullenbak.",
    ),
    (
        SKU_INVALID,
        "Use 1 to 64 letters, digits, dots, underscores or hyphens.",
        "Gebruik 1 tot 64 letters, cijfers, punten, underscores of streepjes.",
    ),
    (
        SKU_TAKEN,
        "Another variant already has this SKU.",
        "Een andere variant heeft deze SKU al.",
    ),
    (
        HANDLE_INVALID,
        "Use 1 to 32 lowercase letters, digits or hyphens, starting with a letter.",
        "Gebruik 1 tot 32 kleine letters, cijfers of streepjes, te beginnen met een letter.",
    ),
    (
        HANDLE_TAKEN,
        "This handle is already in use.",
        "Deze handle is al in gebruik.",
    ),
    (
        OPTION_UNKNOWN,
        "This product has no such option.",
        "Dit product heeft deze optie niet.",
    ),
    (
        OPTION_VALUE_UNKNOWN,
        "This option has no such value.",
        "Deze optie heeft deze waarde niet.",
    ),
    (
        VARIANT_DUPLICATE_COMBINATION,
        "Another variant of this product has the same options.",
        "Een andere variant van dit product heeft dezelfde opties.",
    ),
    (
        VARIANT_ARCHIVED,
        "This variant is archived. Unarchive it first.",
        "Deze variant is gearchiveerd. Haal hem eerst uit het archief.",
    ),
    (
        VARIANT_ORDER_INCOMPLETE,
        "List every variant of this product exactly once.",
        "Noem elke variant van dit product precies één keer.",
    ),
    (
        VARIANT_UNKNOWN,
        "This variant does not exist.",
        "Deze variant bestaat niet.",
    ),
    (
        CUSTOMER_GROUP_UNKNOWN,
        "This customer group does not exist.",
        "Deze klantgroep bestaat niet.",
    ),
    (
        COMPANY_UNKNOWN,
        "This company does not exist.",
        "Dit bedrijf bestaat niet.",
    ),
    (
        MARKET_UNKNOWN,
        "This market does not exist.",
        "Deze markt bestaat niet.",
    ),
    (
        CURRENCY_UNKNOWN,
        "This is not a known currency code.",
        "Dit is geen bekende valutacode.",
    ),
    (
        CURRENCY_NOT_IN_MARKET,
        "This currency is not a currency of every market of the price list.",
        "Deze valuta hoort niet bij elke markt van de prijslijst.",
    ),
    (
        CURRENCY_BASE_HAS_MODE,
        "The base currency always has its own prices.",
        "De basisvaluta heeft altijd eigen prijzen.",
    ),
    (
        MARGIN_RANGE,
        "Enter a margin from -0.99 to 10.",
        "Vul een marge in van -0,99 tot 10.",
    ),
    (
        MARGIN_NOT_ALLOWED,
        "Only a currency derived with a margin has a margin.",
        "Alleen een valuta die met een marge wordt afgeleid heeft een marge.",
    ),
    (
        ROUNDING_INVALID,
        "This rounding rule is not valid.",
        "Deze afrondingsregel is niet geldig.",
    ),
    (
        PRICE_LIST_NOT_FOR_KIND,
        "This kind of price list does not take this field.",
        "Dit soort prijslijst heeft dit veld niet.",
    ),
    (
        PRICE_LIST_ENDS_BEFORE_START,
        "The end must be after the start.",
        "Het einde moet na het begin liggen.",
    ),
    (
        PRICE_TIER_ONE_MISSING,
        "Add a price from quantity 1 for this variant and currency.",
        "Voeg een prijs vanaf aantal 1 toe voor deze variant en valuta.",
    ),
    (
        PRICE_CURRENCY_DERIVED,
        "Prices in this currency are derived from the base currency.",
        "Prijzen in deze valuta worden afgeleid van de basisvaluta.",
    ),
    (
        PRICE_CURRENCY_NOT_OFFERED,
        "The price list does not offer this currency.",
        "De prijslijst biedt deze valuta niet aan.",
    ),
    (
        RATE_INVALID,
        "Enter a rate above zero.",
        "Vul een koers boven nul in.",
    ),
    (
        RATE_SAME_CURRENCY,
        "Choose two different currencies.",
        "Kies twee verschillende valuta.",
    ),
    (
        VARIANT_TAX_CATEGORY_UNKNOWN,
        "This tax category does not exist.",
        "Deze btw-categorie bestaat niet.",
    ),
    (
        TAX_RATE_CATEGORY_UNKNOWN,
        "This tax category does not exist.",
        "Deze btw-categorie bestaat niet.",
    ),
    (
        TAX_RATE_OVERLAPS,
        "Another rate of this zone and category is in effect during this period.",
        "Een ander tarief van deze zone en categorie geldt in deze periode.",
    ),
    (
        TAX_RATE_ENDS_BEFORE_START,
        "The end must be after the start.",
        "Het einde moet na het begin liggen.",
    ),
    (
        TAX_ZONE_MEMBER_TAKEN,
        "This place already belongs to the zone {zone}.",
        "Deze plaats hoort al bij de zone {zone}.",
    ),
    (
        TAX_NO_RATE,
        "There is no {category} tax rate for {country}.",
        "Er is geen btw-tarief {category} voor {country}.",
    ),
    (
        TAX_NO_ORIGIN,
        "This market has no tax origin, so prices that include tax cannot be calculated.",
        "Deze markt heeft geen btw-herkomst, dus prijzen inclusief btw kunnen niet worden berekend.",
    ),
    (
        SHIPPING_METHOD_MARKET_UNKNOWN,
        "This market does not exist.",
        "Deze markt bestaat niet.",
    ),
    (
        SHIPPING_METHOD_COUNTRY_NOT_IN_MARKET,
        "The market does not deliver to this country.",
        "De markt levert niet in dit land.",
    ),
    (
        SHIPPING_METHOD_CURRENCY_NOT_IN_MARKET,
        "This currency is not a currency of the market.",
        "Deze valuta hoort niet bij de markt.",
    ),
    (
        SHIPPING_METHOD_RATES_NO_BASE,
        "Add a rate from 0 g for this currency.",
        "Voeg een tarief vanaf 0 g toe voor deze valuta.",
    ),
    (
        SHIPPING_COUNTRY_NOT_IN_MARKET,
        "The market does not deliver to this country.",
        "De markt levert niet in dit land.",
    ),
];

/// Registers every message key with its English and Dutch text.
pub(crate) fn register(ext: &mut ExtensionBuilder) {
    for (key, label) in labels() {
        ext.message(key, label);
    }
}

/// Every key with its label.
fn labels() -> impl Iterator<Item = (&'static str, Label)> {
    MESSAGES
        .into_iter()
        .map(|(key, en, nl)| (key, Label::new(en).with("nl", nl)))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_message_has_an_english_and_a_dutch_text_of_its_own() {
        for (key, label) in labels() {
            let languages: Vec<&str> = label.languages().map(|(language, _)| language).collect();

            assert_eq!(languages, ["en", "nl"], "{key}");
            assert!(!label.en().is_empty(), "{key}");
            assert!(!label.get("nl").is_empty(), "{key}");
            assert_ne!(label.en(), label.get("nl"), "{key}");
        }
    }
}
