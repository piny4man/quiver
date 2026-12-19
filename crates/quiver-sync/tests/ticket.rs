use iroh::SecretKey;
use quiver_sync::{PairSecret, PairTicket, TicketError};
use url::Url;

fn ticket(relay: Option<&str>) -> PairTicket {
    PairTicket {
        id: SecretKey::generate().public(),
        relay: relay.map(|r| Url::parse(r).unwrap()),
        secret: PairSecret::generate(),
    }
}

#[test]
fn a_ticket_reads_back_from_its_text() {
    for relay in [Some("https://relay.example.com/"), None] {
        let ticket = ticket(relay);
        assert_eq!(ticket.to_string().parse::<PairTicket>(), Ok(ticket));
    }
}

#[test]
fn the_text_fits_a_qr_codes_alphanumeric_mode() {
    let text = ticket(Some("https://relay.example.com/")).to_string();
    assert!(text.starts_with("QUIVER-"), "{text}");
    assert!(
        text.chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '-'),
        "{text}"
    );
}

#[test]
fn a_pasted_ticket_may_be_lowercase_or_wrapped() {
    let ticket = ticket(Some("https://relay.example.com/"));
    let text = ticket.to_string().to_lowercase();
    let (head, tail) = text.split_at(30);
    let pasted = format!("  {head}\n{tail}\n");
    assert_eq!(pasted.parse::<PairTicket>(), Ok(ticket));
}

#[test]
fn other_text_is_not_a_ticket() {
    for text in [
        "",
        "hello",
        "QUIVER-",
        "QUIVER-!!!!",
        "https://relay.example.com",
    ] {
        assert_eq!(
            text.parse::<PairTicket>(),
            Err(TicketError::NotATicket),
            "{text:?}"
        );
    }
}

#[test]
fn a_cut_ticket_is_damaged() {
    let text = ticket(None).to_string();
    let cut = &text[..text.len() - 8];
    assert_eq!(cut.parse::<PairTicket>(), Err(TicketError::Damaged));
}

#[test]
fn a_ticket_from_a_newer_version_says_so() {
    let text = ticket(None).to_string();
    let mut bytes = data_encoding::BASE32_NOPAD
        .decode(text.strip_prefix("QUIVER-").unwrap().as_bytes())
        .unwrap();
    bytes[0] = 9;
    let newer = format!("QUIVER-{}", data_encoding::BASE32_NOPAD.encode(&bytes));
    assert_eq!(newer.parse::<PairTicket>(), Err(TicketError::Version));
}

#[test]
fn every_secret_is_new() {
    assert_ne!(PairSecret::generate(), PairSecret::generate());
}
