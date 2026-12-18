//! The tax calculation: the net, tax and gross of lines and a shipping cost for a
//! destination.

use jiff::Timestamp;
use oxleaf_money::{Currency, Decimal, Exact, RoundingRule};

use super::percent::TaxPercent;
use super::place::{Buyer, Country, Destination, Region};
use super::result::{ShippingPart, ShippingResult, TaxLine, TaxResult, TaxSummary};
use super::shipping;
use super::table::TaxRates;

/// The tax category that always exists, and the one shipping falls to when the lines have
/// no net value.
pub const STANDARD_CATEGORY: &str = "standard";

/// What a tax calculation is asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaxInput {
    /// The currency of every amount.
    pub currency: Currency,
    /// The market's tax origin: the country whose rates an amount that includes tax
    /// contains. Needed only when a line or the shipping includes tax.
    pub origin: Option<Country>,
    /// Where the goods are delivered.
    pub destination: Destination,
    /// Who buys, which decides whether reverse charge applies.
    pub buyer: Buyer,
    /// The configured tax categories in the order they are declared, `standard` first. A
    /// line's category must be one of them; their order orders the result's taxes and
    /// breaks ties in the shipping split.
    pub categories: Vec<String>,
    /// The lines.
    pub lines: Vec<TaxLineInput>,
    /// The shipping cost, if any.
    pub shipping: Option<ShippingInput>,
    /// The moment the rates are taken at.
    pub at: Timestamp,
}

/// One line of a tax calculation.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TaxLineInput {
    /// The caller's key for the line, returned with its result.
    pub key: String,
    /// The line's tax category.
    pub category: String,
    /// The line's whole amount in minor units: unit price times quantity.
    pub amount: i64,
    /// Whether `amount` includes the origin's tax.
    pub includes_tax: bool,
}

/// The shipping cost of a tax calculation.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ShippingInput {
    /// The shipping amount in minor units.
    pub amount: i64,
    /// Whether `amount` includes the origin's tax.
    pub includes_tax: bool,
}

/// Whose rate a calculation looked for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RateRole {
    /// The destination's rate, which taxes the net.
    Destination,
    /// The origin's rate, which an amount that includes tax contains.
    Origin,
}

impl RateRole {
    /// The role's name: `destination` or `origin`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            RateRole::Destination => "destination",
            RateRole::Origin => "origin",
        }
    }
}

impl std::fmt::Display for RateRole {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.as_str())
    }
}

/// Why a tax calculation failed. There is no partial result: one missing rate fails the
/// whole calculation, so nothing is silently left untaxed.
#[derive(Clone, Debug, PartialEq, Eq, thiserror::Error)]
pub enum TaxError {
    /// A line or the shipping includes tax, and there is no origin to take it out with.
    #[error("an amount includes tax, but there is no tax origin")]
    NoTaxOrigin,
    /// No rate is in effect for the category at the destination or the origin, or the
    /// category is not configured.
    #[error("no {role} tax rate for the category {category} in {country}")]
    NoTaxRate {
        /// The country looked up.
        country: Country,
        /// The region looked up; always `None` for the origin.
        region: Option<Region>,
        /// The tax category.
        category: String,
        /// Whose rate it is.
        role: RateRole,
    },
    /// An amount does not fit an `i64` count of minor units.
    #[error("a tax amount overflows")]
    Overflow,
}

/// The tax of `input`'s lines and shipping at its destination, with the rates of `rates`.
///
/// For each line, and each part of the shipping:
///
/// 1. The net is the amount itself, or for an amount that includes tax
///    `round(amount / (1 + origin rate / 100))`, with the origin's rate for the category.
/// 2. The tax is `round(net × destination rate / 100)`; when the amount includes tax and
///    the destination's rate equals the origin's it is `amount − net`, so a customer in the
///    origin country pays exactly the amount. Under reverse charge it is 0.
/// 3. The gross is `net + tax`.
///
/// `round` rounds half away from zero to a whole minor unit. Reverse charge applies to a
/// business with a verified VAT number when the destination and the origin are different
/// EU member states.
///
/// The shipping is split over the categories of the lines by each category's share of the
/// lines' net, the minor units that rounding leaves over going to the largest remainders
/// (ties to the category declared first). Lines without net value, or no lines, put the
/// whole shipping in `standard`.
///
/// # Errors
///
/// - [`TaxError::NoTaxOrigin`] when a line or the shipping includes tax and there is no
///   origin.
/// - [`TaxError::NoTaxRate`] when no rate is in effect for a category at the destination,
///   or at the origin for an amount that includes tax, and when a line's category is not
///   one of `input.categories`.
/// - [`TaxError::Overflow`] when an amount leaves the range of `i64` minor units.
pub fn calculate_tax(input: &TaxInput, rates: &dyn TaxRates) -> Result<TaxResult, TaxError> {
    let includes_tax = input.lines.iter().any(|line| line.includes_tax)
        || input.shipping.is_some_and(|shipping| shipping.includes_tax);
    if includes_tax && input.origin.is_none() {
        return Err(TaxError::NoTaxOrigin);
    }
    let calculator = Calculator {
        input,
        rates,
        reverse_charge: reverse_charge(input),
    };

    let mut lines = Vec::with_capacity(input.lines.len());
    for line in &input.lines {
        if !input.categories.contains(&line.category) {
            return Err(calculator.no_rate(&line.category));
        }
        let taxed = calculator.tax(&line.category, line.amount, line.includes_tax)?;
        lines.push(TaxLine {
            key: line.key.clone(),
            category: line.category.clone(),
            zone: taxed.zone,
            rate: taxed.rate,
            origin_rate: taxed.origin_rate,
            net: taxed.net,
            tax: taxed.tax,
            gross: taxed.gross,
        });
    }

    let shipping = match input.shipping {
        Some(shipping) => calculator.shipping(shipping, &lines)?,
        None => ShippingResult::default(),
    };

    let taxes = summarize(&input.categories, &lines, &shipping.parts)?;
    let net = sum(lines.iter().map(|line| line.net).chain([shipping.net]))?;
    let tax = sum(lines.iter().map(|line| line.tax).chain([shipping.tax]))?;
    let gross = sum(lines.iter().map(|line| line.gross).chain([shipping.gross]))?;
    Ok(TaxResult {
        currency: input.currency,
        reverse_charge: calculator.reverse_charge,
        lines,
        shipping,
        taxes,
        net,
        tax,
        gross,
    })
}

/// Whether reverse charge applies: a business with a verified VAT number (an unverified
/// one counts as none), and an origin and a destination country that are both EU member
/// states and differ.
fn reverse_charge(input: &TaxInput) -> bool {
    let verified = matches!(
        input.buyer,
        Buyer::Business {
            vat_number_verified: true
        }
    );
    let destination = input.destination.country();
    verified
        && input.origin.is_some_and(|origin| {
            origin.is_eu_member() && destination.is_eu_member() && origin != destination
        })
}

/// An amount of one category, taxed.
struct Taxed {
    zone: String,
    rate: TaxPercent,
    origin_rate: Option<TaxPercent>,
    net: i64,
    tax: i64,
    gross: i64,
}

/// Taxes amounts for one input.
struct Calculator<'a> {
    input: &'a TaxInput,
    rates: &'a dyn TaxRates,
    reverse_charge: bool,
}

impl Calculator<'_> {
    /// The net, tax and gross of `amount` in `category`.
    fn tax(&self, category: &str, amount: i64, includes_tax: bool) -> Result<Taxed, TaxError> {
        let destination = self
            .rates
            .rate(&self.input.destination, category, self.input.at)
            .ok_or_else(|| self.no_rate(category))?;
        let origin_rate = if includes_tax {
            Some(self.origin_rate(category)?)
        } else {
            None
        };

        let net = match origin_rate {
            Some(origin_rate) => self.round(
                Decimal::from(amount)
                    .checked_mul(Decimal::ONE_HUNDRED)
                    .and_then(|hundredfold| {
                        hundredfold.checked_div(Decimal::ONE_HUNDRED + origin_rate.value())
                    }),
            )?,
            None => amount,
        };
        let (rate, tax) = if self.reverse_charge {
            (TaxPercent::ZERO, 0)
        } else if origin_rate == Some(destination.rate) {
            let tax = amount.checked_sub(net).ok_or(TaxError::Overflow)?;
            (destination.rate, tax)
        } else {
            let tax = self.round(
                Decimal::from(net)
                    .checked_mul(destination.rate.value())
                    .and_then(|product| product.checked_div(Decimal::ONE_HUNDRED)),
            )?;
            (destination.rate, tax)
        };
        Ok(Taxed {
            zone: destination.zone,
            rate,
            origin_rate,
            net,
            tax,
            gross: net.checked_add(tax).ok_or(TaxError::Overflow)?,
        })
    }

    /// The origin's rate for `category`.
    fn origin_rate(&self, category: &str) -> Result<TaxPercent, TaxError> {
        let country = self.input.origin.ok_or(TaxError::NoTaxOrigin)?;
        self.rates
            .rate(&Destination::in_country(country), category, self.input.at)
            .map(|rate| rate.rate)
            .ok_or_else(|| TaxError::NoTaxRate {
                country,
                region: None,
                category: category.to_owned(),
                role: RateRole::Origin,
            })
    }

    /// The error for a category without a destination rate.
    fn no_rate(&self, category: &str) -> TaxError {
        TaxError::NoTaxRate {
            country: self.input.destination.country(),
            region: self.input.destination.region().cloned(),
            category: category.to_owned(),
            role: RateRole::Destination,
        }
    }

    /// Rounds an exact amount of minor units half away from zero; `None` is an overflow of
    /// the decimal arithmetic before it.
    fn round(&self, exact: Option<Decimal>) -> Result<i64, TaxError> {
        let exact = exact.ok_or(TaxError::Overflow)?;
        // Rounding to the minor unit fails only when the result leaves the range of `i64`.
        Exact::new(exact, self.input.currency)
            .round(RoundingRule::Minor)
            .map(|money| money.minor)
            .map_err(|_| TaxError::Overflow)
    }

    /// The shipping split over the categories of `lines`, each part taxed as a line.
    fn shipping(
        &self,
        shipping: ShippingInput,
        lines: &[TaxLine],
    ) -> Result<ShippingResult, TaxError> {
        let mut nets: Vec<(&str, i64)> = Vec::new();
        for category in &self.input.categories {
            let mut of_category = lines
                .iter()
                .filter(|line| &line.category == category)
                .peekable();
            if of_category.peek().is_some() {
                nets.push((category, sum(of_category.map(|line| line.net))?));
            }
        }

        let mut result = ShippingResult::default();
        for (category, amount) in shipping::split(shipping.amount, &nets)? {
            if amount == 0 {
                continue;
            }
            let taxed = self.tax(category, amount, shipping.includes_tax)?;
            result.parts.push(ShippingPart {
                category: category.to_owned(),
                amount,
                zone: taxed.zone,
                rate: taxed.rate,
                origin_rate: taxed.origin_rate,
                net: taxed.net,
                tax: taxed.tax,
                gross: taxed.gross,
            });
        }
        result.net = sum(result.parts.iter().map(|part| part.net))?;
        result.tax = sum(result.parts.iter().map(|part| part.tax))?;
        result.gross = sum(result.parts.iter().map(|part| part.gross))?;
        Ok(result)
    }
}

/// The lines and shipping parts summed per zone, category and rate, in the order the
/// categories are declared.
fn summarize(
    categories: &[String],
    lines: &[TaxLine],
    parts: &[ShippingPart],
) -> Result<Vec<TaxSummary>, TaxError> {
    let amounts = lines
        .iter()
        .map(|line| (&line.zone, &line.category, line.rate, line.net, line.tax))
        .chain(
            parts
                .iter()
                .map(|part| (&part.zone, &part.category, part.rate, part.net, part.tax)),
        );
    let mut taxes: Vec<TaxSummary> = Vec::new();
    for (zone, category, rate, net, tax) in amounts {
        let existing = taxes.iter_mut().find(|summary| {
            &summary.zone == zone && &summary.category == category && summary.rate == rate
        });
        match existing {
            Some(summary) => {
                summary.net = summary.net.checked_add(net).ok_or(TaxError::Overflow)?;
                summary.tax = summary.tax.checked_add(tax).ok_or(TaxError::Overflow)?;
            }
            None => taxes.push(TaxSummary {
                zone: zone.clone(),
                category: category.clone(),
                rate,
                net,
                tax,
            }),
        }
    }
    // A stable sort keeps the order of first appearance within a category.
    taxes.sort_by_key(|summary| {
        categories
            .iter()
            .position(|category| category == &summary.category)
            .unwrap_or(usize::MAX)
    });
    Ok(taxes)
}

/// The checked sum of `amounts`.
fn sum(amounts: impl IntoIterator<Item = i64>) -> Result<i64, TaxError> {
    amounts.into_iter().try_fold(0_i64, |total, amount| {
        total.checked_add(amount).ok_or(TaxError::Overflow)
    })
}
