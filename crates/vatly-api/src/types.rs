//! Resources the API returns and the bodies it accepts, as the
//! [OpenAPI spec](https://docs.vatly.com/openapi.yaml) defines them.
//!
//! Fields are `camelCase` on the wire and `snake_case` in Rust. Enumerations keep values this
//! crate does not know yet in an `Other` variant, so a new status from the API never breaks
//! deserialization.

use std::collections::BTreeMap;
use std::fmt;

use jiff::Timestamp;
use serde::{Deserialize, Serialize};

/// Arbitrary string key-value metadata: up to 50 keys of up to 40 characters, values up to 500.
pub type Metadata = BTreeMap<String, String>;

/// Reads metadata the API may send as an object, `null`, or an empty array `[]` (PHP's empty
/// array), which this crate reads as an empty map.
fn metadata<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Option<Metadata>, D::Error> {
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum Wire {
        Map(Metadata),
        List(Vec<serde_json::Value>),
    }
    match Option::<Wire>::deserialize(deserializer)? {
        None => Ok(None),
        Some(Wire::Map(map)) => Ok(Some(map)),
        Some(Wire::List(items)) if items.is_empty() => Ok(Some(Metadata::new())),
        Some(Wire::List(_)) => Err(serde::de::Error::custom("metadata must be an object")),
    }
}

macro_rules! string_enum {
    ($(#[$meta:meta])* $name:ident { $($(#[$vmeta:meta])* $variant:ident = $value:literal),+ $(,)? }) => {
        $(#[$meta])*
        #[derive(Debug, Clone, PartialEq, Eq, Hash)]
        #[non_exhaustive]
        pub enum $name {
            $($(#[$vmeta])* $variant,)+
            /// A value this version of the crate does not know.
            Other(String),
        }

        impl $name {
            /// The value as the API spells it.
            pub fn as_str(&self) -> &str {
                match self {
                    $(Self::$variant => $value,)+
                    Self::Other(value) => value,
                }
            }
        }

        impl From<&str> for $name {
            fn from(value: &str) -> Self {
                match value {
                    $($value => Self::$variant,)+
                    other => Self::Other(other.to_owned()),
                }
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(self.as_str())
            }
        }

        impl Serialize for $name {
            fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(self.as_str())
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                let value = String::deserialize(deserializer)?;
                Ok(Self::from(value.as_str()))
            }
        }
    };
}

string_enum!(
    /// A checkout's status.
    CheckoutStatus { Created = "created", Paid = "paid", Canceled = "canceled", Failed = "failed", Expired = "expired" }
);
string_enum!(
    /// An order's status. A failed renewal stays `pending` while Vatly retries.
    OrderStatus { Created = "created", Pending = "pending", Paid = "paid", Canceled = "canceled", Expired = "expired" }
);
string_enum!(
    /// A subscription's status.
    SubscriptionStatus {
        Active = "active", Created = "created", Trial = "trial", OnGracePeriod = "on_grace_period",
        Paused = "paused", Canceled = "canceled",
    }
);
string_enum!(
    /// A refund's status.
    RefundStatus {
        Pending = "pending", Queued = "queued", Processing = "processing", Refunded = "refunded",
        Failed = "failed", Canceled = "canceled",
    }
);
string_enum!(
    /// A chargeback's status.
    ChargebackStatus {
        Pending = "pending", RequiresAmountReview = "requires_amount_review", Accepted = "accepted",
        Rejected = "rejected", EvidenceSubmitted = "evidence_submitted", Won = "won", Lost = "lost",
    }
);
string_enum!(
    /// Why an order or subscription was canceled.
    CancellationReason {
        PaymentFailure = "payment_failure", MerchantRequest = "merchant_request", CustomerRequest = "customer_request",
    }
);
string_enum!(
    /// Whether a price includes taxes.
    TaxBehavior { Exclusive = "exclusive", Inclusive = "inclusive" }
);
string_enum!(
    /// What a product is, for tax purposes.
    ProductType {
        Saas = "saas", Ebook = "ebook", DigitalDownload = "digital_download", OnlineCourse = "online_course",
        Audiobook = "audiobook",
    }
);
string_enum!(
    /// A catalogue entry's review status.
    ProductStatus { Active = "active", Pending = "pending", Rejected = "rejected" }
);
string_enum!(
    /// The review status of a product's pending update.
    UpdateStatus { Pending = "pending", Reviewing = "reviewing" }
);
string_enum!(
    /// A billing interval.
    Interval { Day = "day", Week = "week", Month = "month", Year = "year" }
);
string_enum!(
    /// A stored payment method.
    MandateMethod { Card = "card", SepaDebit = "sepa_debit", Paypal = "paypal", BacsDebit = "bacs_debit" }
);
string_enum!(
    /// The outcome a test helper simulates.
    SimulatedPaymentStatus { Paid = "paid", Failed = "failed" }
);

/// A monetary value: a decimal string with the currency's minor-unit count of decimals.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Money {
    pub value: String,
    pub currency: String,
}

impl Money {
    pub fn new(currency: impl Into<String>, value: impl Into<String>) -> Self {
        Self { currency: currency.into(), value: value.into() }
    }

    /// An amount in euros, such as `Money::eur("10.00")`.
    pub fn eur(value: impl Into<String>) -> Self {
        Self::new("EUR", value)
    }

    /// The amount in cents, read from the decimal string without floating point.
    pub fn to_cents(&self) -> i64 {
        let (negative, value) = match self.value.strip_prefix('-') {
            Some(rest) => (true, rest),
            None => (false, self.value.as_str()),
        };
        let (major, minor) = value.split_once('.').unwrap_or((value, "0"));
        let minor: String = minor.chars().chain(std::iter::repeat('0')).take(2).collect();
        let cents = major.parse::<i64>().unwrap_or(0) * 100 + minor.parse::<i64>().unwrap_or(0);
        if negative { -cents } else { cents }
    }

    /// An amount from cents, with two decimals.
    pub fn from_cents(currency: impl Into<String>, cents: i64) -> Self {
        let sign = if cents < 0 { "-" } else { "" };
        let abs = cents.unsigned_abs();
        Self::new(currency, format!("{sign}{}.{:02}", abs / 100, abs % 100))
    }
}

/// A link to a resource or a hosted page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Link {
    pub href: String,
    #[serde(rename = "type")]
    pub kind: String,
}

/// A billing address. Every field is optional.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BillingAddress {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub full_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub company_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tax_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub street_and_number: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub street_additional: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub city: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub region: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub postal_code: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub country: Option<String>,
}

/// The customer details on an order: a billing address with the email.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BillingDetails {
    #[serde(flatten)]
    pub address: BillingAddress,
    #[serde(default)]
    pub email: Option<String>,
}

/// Links of a page of results.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaginationLinks {
    #[serde(rename = "self")]
    pub self_link: Link,
    #[serde(default)]
    pub next: Option<Link>,
    #[serde(default)]
    pub prev: Option<Link>,
}

/// One page of a list endpoint. Use the last item's ID with [`ListParams::starting_after`] for the
/// next page, or [`Page::next_cursor`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Page<T> {
    pub data: Vec<T>,
    pub count: u64,
    pub links: PaginationLinks,
}

impl<T: HasId> Page<T> {
    /// The cursor for the next page, when there is one.
    pub fn next_cursor(&self) -> Option<&str> {
        self.links.next.as_ref()?;
        self.data.last().map(HasId::id)
    }
}

/// A resource with an ID, for cursor pagination.
pub trait HasId {
    fn id(&self) -> &str;
}

/// Pagination parameters of list endpoints.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ListParams {
    /// 1 to 100; the API's default is 10.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub limit: Option<u8>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub starting_after: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ending_before: Option<String>,
}

impl ListParams {
    pub fn limit(limit: u8) -> Self {
        Self { limit: Some(limit), ..Self::default() }
    }

    pub fn starting_after(mut self, id: impl Into<String>) -> Self {
        self.starting_after = Some(id.into());
        self
    }

    pub fn ending_before(mut self, id: impl Into<String>) -> Self {
        self.ending_before = Some(id.into());
        self
    }
}

macro_rules! has_id {
    ($($ty:ty),+) => { $(impl HasId for $ty { fn id(&self) -> &str { &self.id } })+ };
}

/// The `self` link most resources carry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SelfLinks {
    #[serde(rename = "self")]
    pub self_link: Link,
}

// ---------------------------------------------------------------------------------------------
// Checkouts
// ---------------------------------------------------------------------------------------------

/// A hosted checkout. Send the customer to `links.checkout_url`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Checkout {
    pub id: String,
    pub resource: String,
    pub customer_id: Option<String>,
    pub order_id: Option<String>,
    pub testmode: bool,
    pub redirect_url_success: String,
    pub redirect_url_canceled: String,
    #[serde(default, deserialize_with = "metadata")]
    pub metadata: Option<Metadata>,
    #[serde(default)]
    pub locale: Option<String>,
    pub status: CheckoutStatus,
    #[serde(default)]
    pub expires_at: Option<Timestamp>,
    pub created_at: Timestamp,
    pub links: CheckoutLinks,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckoutLinks {
    pub checkout_url: Link,
    #[serde(rename = "self")]
    pub self_link: Link,
    #[serde(default)]
    pub order: Option<Link>,
}

/// A product in a checkout: a one-off product or a subscription plan.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckoutProduct {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quantity: Option<u32>,
    /// A price for this checkout instead of the product's base price, in EUR.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub price: Option<Money>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trial_days: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Metadata>,
}

impl CheckoutProduct {
    pub fn new(id: impl Into<String>) -> Self {
        Self { id: id.into(), quantity: None, price: None, trial_days: None, metadata: None }
    }

    pub fn quantity(mut self, quantity: u32) -> Self {
        self.quantity = Some(quantity);
        self
    }

    pub fn trial_days(mut self, days: u32) -> Self {
        self.trial_days = Some(days);
        self
    }

    pub fn price(mut self, price: Money) -> Self {
        self.price = Some(price);
        self
    }
}

/// The amount of a checkout discount: a percentage or a fixed EUR amount, not both.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub enum DiscountValue {
    /// Above 0 and below 100, with at most three decimals, such as `"20"` or `"12.5"`.
    Percentage(String),
    /// A fixed amount in EUR, on the same tax basis as the products' prices.
    Amount(Money),
}

/// A discount on a whole checkout. The API takes at most one for now.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CheckoutDiscount {
    /// Label shown on the checkout and the invoice.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(flatten)]
    pub value: DiscountValue,
}

impl CheckoutDiscount {
    pub fn percentage(percentage: impl ToString) -> Self {
        Self { description: None, value: DiscountValue::Percentage(percentage.to_string()) }
    }

    pub fn amount(amount: Money) -> Self {
        Self { description: None, value: DiscountValue::Amount(amount) }
    }

    pub fn description(mut self, description: impl Into<String>) -> Self {
        self.description = Some(description.into());
        self
    }
}

/// The body of `POST /checkouts`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateCheckout {
    pub products: Vec<CheckoutProduct>,
    pub redirect_url_success: String,
    pub redirect_url_canceled: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub customer_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub billing_address: Option<BillingAddress>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Metadata>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub locale: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub discounts: Option<Vec<CheckoutDiscount>>,
}

impl CreateCheckout {
    pub fn new(
        products: Vec<CheckoutProduct>,
        redirect_url_success: impl Into<String>,
        redirect_url_canceled: impl Into<String>,
    ) -> Self {
        Self {
            products,
            redirect_url_success: redirect_url_success.into(),
            redirect_url_canceled: redirect_url_canceled.into(),
            customer_id: None,
            billing_address: None,
            metadata: None,
            locale: None,
            discounts: None,
        }
    }
}

// ---------------------------------------------------------------------------------------------
// Customers
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Customer {
    pub id: String,
    pub resource: String,
    pub testmode: bool,
    /// Internationalized domains come back in Punycode.
    pub email: String,
    pub name: Option<String>,
    pub created_at: Timestamp,
    #[serde(default, deserialize_with = "metadata")]
    pub metadata: Option<Metadata>,
    pub links: SelfLinks,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateCustomer {
    pub email: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Metadata>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateCustomer {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub email: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreatePortalSession {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub return_url: Option<String>,
}

/// A customer portal session. Redirect the customer to `url` before `expires_at`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PortalSession {
    pub url: String,
    pub expires_at: Timestamp,
    pub return_url: Option<String>,
}

// ---------------------------------------------------------------------------------------------
// Catalogue
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OneOffProduct {
    pub id: String,
    pub resource: String,
    pub testmode: bool,
    pub name: String,
    pub description: String,
    pub base_price: Money,
    pub tax_behavior: TaxBehavior,
    pub product_type: ProductType,
    pub status: ProductStatus,
    pub archived_at: Option<Timestamp>,
    #[serde(default)]
    pub pending_updates: Option<serde_json::Value>,
    #[serde(default)]
    pub update_status: Option<UpdateStatus>,
    pub created_at: Timestamp,
    pub links: SelfLinks,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubscriptionPlan {
    pub id: String,
    pub resource: String,
    pub testmode: bool,
    pub name: String,
    pub description: String,
    pub base_price: Money,
    pub tax_behavior: TaxBehavior,
    pub interval: Interval,
    pub interval_count: u32,
    pub product_type: ProductType,
    pub status: ProductStatus,
    pub archived_at: Option<Timestamp>,
    #[serde(default)]
    pub pending_updates: Option<serde_json::Value>,
    #[serde(default)]
    pub update_status: Option<UpdateStatus>,
    pub created_at: Timestamp,
    pub links: SelfLinks,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateOneOffProduct {
    pub name: String,
    pub description: String,
    pub base_price: Money,
    pub product_type: ProductType,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tax_behavior: Option<TaxBehavior>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateOneOffProduct {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_price: Option<Money>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub product_type: Option<ProductType>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateSubscriptionPlan {
    pub name: String,
    pub description: String,
    pub base_price: Money,
    pub product_type: ProductType,
    pub interval: Interval,
    pub interval_count: u32,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tax_behavior: Option<TaxBehavior>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateSubscriptionPlan {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub base_price: Option<Money>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub product_type: Option<ProductType>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interval: Option<Interval>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub interval_count: Option<u32>,
}

/// Parameters of the catalogue list endpoints.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogueListParams {
    #[serde(flatten)]
    pub page: ListParams,
    /// Include archived entries, told apart by a non-null `archived_at`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub include_archived: Option<bool>,
}

// ---------------------------------------------------------------------------------------------
// Orders, refunds, chargebacks
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaxSummaryRate {
    pub name: String,
    pub percentage: f64,
    pub taxable_percentage: f64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TaxSummaryItem {
    pub tax_rate: TaxSummaryRate,
    pub amount: Money,
}

/// A discount applied to an order or order line. `amount` always excludes taxes.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Discount {
    /// Shared by the order's discount and its shares on each line.
    pub id: Option<String>,
    pub description: Option<String>,
    /// Such as `percentage` or `amount`; an open list.
    pub discount_type: Option<String>,
    pub percentage: Option<String>,
    pub amount: Money,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrderLineRelatedResources {
    #[serde(default)]
    pub subscription_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrderLine {
    pub id: String,
    pub resource: String,
    pub description: String,
    pub quantity: i64,
    pub base_price: Money,
    pub total: Money,
    pub subtotal: Money,
    pub taxes: Vec<TaxSummaryItem>,
    #[serde(default)]
    pub discounts: Vec<Discount>,
    #[serde(default)]
    pub product_type: Option<String>,
    #[serde(default)]
    pub product_id: Option<String>,
    #[serde(default)]
    pub related_resources: Option<OrderLineRelatedResources>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OrderLinks {
    #[serde(rename = "self")]
    pub self_link: Link,
    #[serde(default)]
    pub customer: Option<Link>,
    pub customer_invoice: Link,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Order {
    pub id: String,
    pub resource: String,
    pub customer_id: Option<String>,
    pub testmode: bool,
    #[serde(default, deserialize_with = "metadata")]
    pub metadata: Option<Metadata>,
    #[serde(default)]
    pub payment_method: Option<String>,
    pub created_at: Timestamp,
    pub status: OrderStatus,
    #[serde(default)]
    pub cancellation_reason: Option<CancellationReason>,
    #[serde(default)]
    pub invoice_number: Option<String>,
    pub total: Money,
    pub subtotal: Money,
    pub reversed_subtotal: Money,
    pub refundable_subtotal: Money,
    pub tax_summary: Vec<TaxSummaryItem>,
    pub lines: Vec<OrderLine>,
    #[serde(default)]
    pub customer_details: BillingDetails,
    #[serde(default)]
    pub discounts: Vec<Discount>,
    pub links: OrderLinks,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RefundLine {
    pub id: String,
    pub resource: String,
    pub description: String,
    pub quantity: i64,
    pub base_price: Money,
    pub total: Money,
    pub subtotal: Money,
    pub taxes: Vec<TaxSummaryItem>,
    /// The `id` of the line on the original order this refund line reverses: the `item_id` a
    /// partial refund was requested for. A partial refund's line has quantity 1 and an amount,
    /// not a number of refunded units.
    #[serde(default)]
    pub original_order_line_id: Option<String>,
    /// The original order line's `product_type`, such as `one_off_product` or `subscription`.
    #[serde(default)]
    pub product_type: Option<String>,
    /// The original order line's `product_id`. `None` when that line has no product.
    #[serde(default)]
    pub product_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ReversalLinks {
    #[serde(rename = "self")]
    pub self_link: Link,
    pub original_order: Link,
    #[serde(default)]
    pub order: Option<Link>,
    #[serde(default)]
    pub customer_invoice: Option<Link>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Refund {
    pub id: String,
    pub resource: String,
    pub order_id: Option<String>,
    #[serde(default, deserialize_with = "metadata")]
    pub metadata: Option<Metadata>,
    pub customer_id: String,
    pub testmode: bool,
    pub created_at: Timestamp,
    pub status: RefundStatus,
    pub original_order_id: String,
    pub total: Money,
    pub subtotal: Money,
    pub tax_summary: Vec<TaxSummaryItem>,
    pub lines: Vec<RefundLine>,
    pub links: ReversalLinks,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Chargeback {
    pub id: String,
    pub resource: String,
    pub customer_id: String,
    pub testmode: bool,
    pub created_at: Timestamp,
    pub status: ChargebackStatus,
    pub amount: Money,
    pub settlement_amount: Money,
    pub total: Money,
    pub subtotal: Money,
    pub tax_summary: Vec<TaxSummaryItem>,
    pub reason: String,
    pub original_order_id: String,
    pub order_id: Option<String>,
    pub links: ReversalLinks,
}

/// One order line to refund, and how much of it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct RefundItem {
    pub item_id: String,
    pub amount: Money,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description_additional_line: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateRefund {
    pub items: Vec<RefundItem>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Metadata>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateFullRefund {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub metadata: Option<Metadata>,
}

// ---------------------------------------------------------------------------------------------
// Subscriptions
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Mandate {
    pub method: MandateMethod,
    pub masked_identifier: Option<String>,
}

/// A change scheduled for the next billing cycle.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScheduledSubscriptionUpdate {
    pub subscription_plan_id: String,
    pub name: String,
    pub description: String,
    pub base_price: Money,
    pub quantity: u32,
    pub interval: Interval,
    pub interval_count: u32,
    pub effective_at: Timestamp,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SubscriptionLinks {
    #[serde(rename = "self")]
    pub self_link: Link,
    pub customer: Link,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Subscription {
    pub id: String,
    pub resource: String,
    pub customer_id: String,
    pub subscription_plan_id: String,
    pub testmode: bool,
    pub name: String,
    pub description: String,
    #[serde(default)]
    pub billing_address: Option<BillingAddress>,
    pub base_price: Money,
    pub quantity: u32,
    pub interval: Interval,
    pub interval_count: u32,
    pub status: SubscriptionStatus,
    #[serde(default)]
    pub cancellation_reason: Option<CancellationReason>,
    #[serde(default)]
    pub mandate: Option<Mandate>,
    #[serde(default)]
    pub started_at: Option<Timestamp>,
    #[serde(default)]
    pub ended_at: Option<Timestamp>,
    #[serde(default)]
    pub canceled_at: Option<Timestamp>,
    #[serde(default)]
    pub renewed_at: Option<Timestamp>,
    #[serde(default)]
    pub renewed_until: Option<Timestamp>,
    #[serde(default)]
    pub next_renewal_at: Option<Timestamp>,
    #[serde(default)]
    pub trial_until: Option<Timestamp>,
    #[serde(default)]
    pub scheduled_update: Option<ScheduledSubscriptionUpdate>,
    pub links: SubscriptionLinks,
}

/// The body of `PATCH /subscriptions/{id}`: change the plan, quantity or price.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateSubscription {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub subscription_plan_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub quantity: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub price: Option<Money>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub prorate: Option<bool>,
    /// `false` swaps now without a charge; the next renewal bills the new price.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub proration_charge: Option<bool>,
    /// `false` schedules the change for the next billing cycle.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub apply_immediately: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub invoice_immediately: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub anchor: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub reset_anchor: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trial_until: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateSubscriptionBilling {
    pub redirect_url_success: String,
    pub redirect_url_canceled: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub billing_address: Option<BillingAddress>,
}

// ---------------------------------------------------------------------------------------------
// Webhook endpoints and events
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebhookEndpoint {
    pub id: String,
    pub resource: String,
    pub testmode: bool,
    pub url: String,
    pub enabled_events: Vec<String>,
    pub created_at: Timestamp,
    pub links: SelfLinks,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct CreateWebhookEndpoint {
    pub url: String,
    pub secret: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled_events: Option<Vec<String>>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateWebhookEndpoint {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub secret: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub enabled_events: Option<Vec<String>>,
}

/// A past webhook event, as `GET /webhook-events/{id}` returns it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WebhookEvent {
    pub id: String,
    pub resource: String,
    pub event_name: String,
    #[serde(default)]
    pub reason: Option<String>,
    pub entity_type: String,
    pub entity_id: String,
    pub object: serde_json::Value,
    pub created_at: Timestamp,
    pub testmode: bool,
    pub links: SelfLinks,
}

/// A link to a hosted page, such as a billing update page.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostedLink {
    pub href: String,
    #[serde(rename = "type")]
    pub kind: String,
}

// ---------------------------------------------------------------------------------------------
// Test helpers
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FastForwardRenewal {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub payment_status: Option<SimulatedPaymentStatus>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure_reason: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SimulatePayment {
    pub payment_status: SimulatedPaymentStatus,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub failure_reason: Option<String>,
}

has_id!(Checkout, Customer, OneOffProduct, SubscriptionPlan, Order, Refund, Chargeback, Subscription, WebhookEndpoint);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn money_converts_to_cents_without_floating_point() {
        assert_eq!(Money::eur("10.00").to_cents(), 1000);
        assert_eq!(Money::eur("0.07").to_cents(), 7);
        assert_eq!(Money::eur("-12.5").to_cents(), -1250);
        assert_eq!(Money::eur("19.999").to_cents(), 1999);
        assert_eq!(Money::eur("3").to_cents(), 300);
        assert_eq!(Money::from_cents("EUR", -1205), Money::eur("-12.05"));
        assert_eq!(Money::from_cents("USD", 7).value, "0.07");
    }

    #[test]
    fn metadata_accepts_an_empty_array() {
        #[derive(Deserialize)]
        struct Holder {
            #[serde(default, deserialize_with = "metadata")]
            metadata: Option<Metadata>,
        }
        let read = |json: &str| serde_json::from_str::<Holder>(json).map(|h| h.metadata);
        assert_eq!(read(r#"{"metadata":[]}"#).unwrap(), Some(Metadata::new()));
        assert_eq!(read(r#"{"metadata":null}"#).unwrap(), None);
        assert_eq!(read(r#"{}"#).unwrap(), None);
        assert_eq!(read(r#"{"metadata":{"a":"1"}}"#).unwrap().unwrap()["a"], "1");
        assert!(read(r#"{"metadata":["x"]}"#).is_err());
    }

    #[test]
    fn unknown_enum_values_survive_a_round_trip() {
        let status: OrderStatus = serde_json::from_str(r#""refunding""#).unwrap();
        assert_eq!(status, OrderStatus::Other("refunding".into()));
        assert_eq!(serde_json::to_string(&status).unwrap(), r#""refunding""#);
        assert_eq!(serde_json::from_str::<OrderStatus>(r#""paid""#).unwrap(), OrderStatus::Paid);
    }

    #[test]
    fn unknown_fields_and_values_are_ignored_and_new_refund_line_fields_are_optional() {
        let line = |extra: serde_json::Value| {
            let mut line = serde_json::json!({
                "id": "refund_item_1", "resource": "refundline", "description": "Pro (Refund)", "quantity": 1,
                "basePrice": {"value": "-5.00", "currency": "EUR"}, "total": {"value": "-6.05", "currency": "EUR"},
                "subtotal": {"value": "-5.00", "currency": "EUR"}, "taxes": [],
            });
            line.as_object_mut().unwrap().extend(extra.as_object().unwrap().clone());
            serde_json::from_value::<RefundLine>(line).unwrap()
        };
        // A refund line from before the fields existed.
        let old = line(serde_json::json!({}));
        assert_eq!((old.original_order_line_id, old.product_type, old.product_id), (None, None, None));
        // Today's fields, plus a field and a product type this crate does not know.
        let new = line(serde_json::json!({
            "originalOrderLineId": "order_item_1", "productType": "bundle_from_the_future", "productId": null,
            "somethingNew": {"nested": [1, 2]},
        }));
        assert_eq!(new.original_order_line_id.as_deref(), Some("order_item_1"));
        assert_eq!(new.product_type.as_deref(), Some("bundle_from_the_future"));
        assert_eq!(new.product_id, None);
    }

    #[test]
    fn checkout_discounts_serialize_as_the_api_expects() {
        let mut body = CreateCheckout::new(vec![CheckoutProduct::new("plan_1").quantity(2)], "https://s", "https://c");
        body.discounts = Some(vec![CheckoutDiscount::percentage(20).description("Black Friday")]);
        let json = serde_json::to_value(&body).unwrap();
        assert_eq!(
            json,
            serde_json::json!({
                "products": [{"id": "plan_1", "quantity": 2}],
                "redirectUrlSuccess": "https://s",
                "redirectUrlCanceled": "https://c",
                "discounts": [{"description": "Black Friday", "percentage": "20"}],
            })
        );

        let amount = serde_json::to_value(CheckoutDiscount::amount(Money::eur("10.00"))).unwrap();
        assert_eq!(amount, serde_json::json!({"amount": {"value": "10.00", "currency": "EUR"}}));
    }
}
