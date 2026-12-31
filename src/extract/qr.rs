//! Read only the invoice identifiers. A QR amount can be the pre-tax subtotal.
use super::Candidates;
use image::GrayImage;

fn invoice(payload: &[u8]) -> Option<(&str, String)> {
    let text = std::str::from_utf8(payload).ok()?;
    let mut fields = text.trim_end_matches(',').split(',').map(str::trim);
    let ["01", kind, code, number, price, issued, check, tail] =
        std::array::from_fn(|_| fields.next().unwrap_or(""))
    else {
        return None;
    };
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    let known = match kind {
        "31" | "32" => code.is_empty() && number.len() == 20,
        "01" | "04" | "08" | "10" | "11" | "14" => {
            matches!(code.len(), 10 | 12) && digits(code) && number.len() == 8
        }
        _ => false,
    };
    if !known
        || fields.next().is_some()
        || !digits(number)
        || !digits(check)
        || tail.len() != 4
        || !tail.bytes().all(|b| b.is_ascii_hexdigit())
        || issued.len() != 8
        || !digits(issued)
    {
        return None;
    }
    let (_, "") = super::amount(price)? else {
        return None;
    };
    let (date, "") = super::date(issued)? else {
        return None;
    };
    Some((number, date))
}

pub(super) fn read(image: &GrayImage, fields: &mut Candidates) -> bool {
    let mut found = false;
    let mut scanner = quircs::Quirc::default();
    for code in scanner
        .identify(image.width() as usize, image.height() as usize, image)
        .flatten()
    {
        if let Ok(data) = code.decode()
            && let Some((number, date)) = invoice(&data.payload)
        {
            fields.number.push(number.to_owned());
            fields.date.push(date);
            found = true;
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_structured_invoice_qr_payloads_supply_a_number_and_date() {
        assert_eq!(
            invoice(b"01,32,,26001123456789001234,90.90,20261231,,F09C"),
            Some(("26001123456789001234", "2026-12-31".into()))
        );
        assert_eq!(
            invoice(b"01,10,012345678901,00001234,82.20,20240229,00001234567890123456,AC4D,"),
            Some(("00001234", "2024-02-29".into()))
        );
        for other in [
            "https://example.org/01,32,,26001123456789001234,90.90,20261231,,F09C",
            "01,32,,00001234,90.90,20261231,,F09C",
            "01,32,,26001123456789001234,90.90,20260229,,F09C",
            "01,32,,26001123456789001234,90.90,20261231,,",
            "01,32,,26001123456789001234,90.90,20261231,,F09C,extra",
        ] {
            assert!(invoice(other.as_bytes()).is_none(), "{other}");
        }
    }
}
