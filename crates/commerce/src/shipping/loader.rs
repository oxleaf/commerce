//! The loader that feeds [`oxleaf_commerce_pricing::quote_shipping`]: [`load_snapshots`] reads the
//! methods of a market with their countries, rates and free-from amounts as
//! [`ShippingMethodSnapshot`]s. It only reads and converts; which method applies, and at what
//! amount, is the pricing crate's rule.

use laravel::str::Uuid;
use oxleaf::Error;
use oxleaf_commerce_pricing::{MarketHandle, ShippingMethodSnapshot, ShippingMethodStatus};

use super::rows_of;
use crate::catalog::db_failed;
use crate::models::{ShippingMethod, ShippingMethodStatus as StoredStatus, ShippingNames};

/// The methods of the market `market` as snapshots, by `position`, then `handle`: four queries,
/// however many methods there are. Each snapshot's name is the one [`name_for`] chooses for
/// `locale`.
///
/// # Errors
///
/// `Internal` when the database fails or holds a code that is no country or currency.
pub(crate) async fn load_snapshots(
    market: &str,
    locale: Option<&str>,
) -> Result<Vec<ShippingMethodSnapshot>, Error> {
    let methods: Vec<ShippingMethod> = ShippingMethod::query()
        .use_write_connection()
        .filter(ShippingMethod::market.eq(market))
        .order_by(ShippingMethod::position.asc())
        .order_by(ShippingMethod::handle.asc())
        .get()
        .await
        .map_err(db_failed)?;
    let ids: Vec<Uuid> = methods.iter().map(|method| method.id).collect();
    let mut rows = rows_of(&ids).await?;
    Ok(methods
        .into_iter()
        .map(|method| {
            let of_method = rows.remove(&method.id).unwrap_or_default();
            ShippingMethodSnapshot {
                name: name_for(&method.names, locale).to_owned(),
                handle: method.handle,
                market: MarketHandle::new(method.market),
                carrier: method.carrier,
                status: match method.status {
                    StoredStatus::Active => ShippingMethodStatus::Active,
                    StoredStatus::Inactive => ShippingMethodStatus::Inactive,
                },
                position: method.position,
                prices_include_tax: method.prices_include_tax,
                max_weight_g: method.max_weight_g,
                countries: of_method.countries,
                rates: of_method.rates,
                free_from: of_method.free_from,
            }
        })
        .collect())
}

/// The name of `names` for `locale`: the text of that locale exactly, else of its language
/// subtag (`en` for `en-GB`), else the first one stored. Without a locale, as for a quote of a
/// market rather than a site, it is the first one stored; without names, it is empty.
pub(crate) fn name_for<'n>(names: &'n ShippingNames, locale: Option<&str>) -> &'n str {
    let text_of = |wanted: &str| {
        names
            .iter()
            .find(|(stored, _)| *stored == wanted)
            .map(|(_, text)| text)
    };
    let language = locale
        .and_then(|locale| locale.split_once('-'))
        .map(|(language, _)| language);
    locale
        .and_then(text_of)
        .or_else(|| language.and_then(text_of))
        .or_else(|| names.iter().next().map(|(_, text)| text))
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::name_for;
    use crate::models::ShippingNames;

    fn names(entries: &[(&str, &str)]) -> ShippingNames {
        ShippingNames::new(
            entries
                .iter()
                .map(|(locale, text)| ((*locale).to_owned(), (*text).to_owned()))
                .collect(),
        )
    }

    #[test]
    fn the_name_is_the_locale_s_then_its_language_s_then_the_first_stored() {
        let pickup = names(&[("nl", "Afhalen"), ("en-GB", "Collect"), ("en", "Pick up")]);

        assert_eq!(name_for(&pickup, Some("en-GB")), "Collect");
        assert_eq!(name_for(&pickup, Some("en")), "Pick up");
        assert_eq!(name_for(&pickup, Some("en-US")), "Pick up");
        assert_eq!(name_for(&pickup, Some("nl-BE")), "Afhalen");
        assert_eq!(name_for(&pickup, Some("de")), "Afhalen");
        assert_eq!(name_for(&pickup, Some("zh-Hant-TW")), "Afhalen");
        assert_eq!(name_for(&pickup, None), "Afhalen");
        assert_eq!(name_for(&names(&[]), Some("en")), "");
    }
}
