use super::*;
use crate::{DeviceKey, Invite};

#[test]
fn android_decoder_reads_the_qr_produced_by_settings() {
    let invite = Invite {
        address: "192.168.100.242:57433"
            .parse()
            .expect("fixture IPv4 address"),
        inviter_id: DeviceKey::generate().public(),
        token: [42; 32],
    };
    let uri = invite.to_uri();
    let matrix = QrMatrix::encode(uri.as_bytes()).expect("pairing URI fits");
    let border = 4;
    let cell = 4;
    let width = (matrix.size() + 2 * border) * cell;
    let mut pixels = vec![255; width * width];
    for row in 0..matrix.size() {
        for col in 0..matrix.size() {
            if matrix.get(row, col) {
                let x = (col + border) * cell;
                let y = (row + border) * cell;
                for dy in 0..cell {
                    pixels[(y + dy) * width + x..(y + dy) * width + x + cell].fill(0);
                }
            }
        }
    }
    let mut reader = quircs::Quirc::default();
    let mut codes = reader.identify(width, width, &pixels);
    let code = codes.next().expect("find the QR").expect("extract the QR");
    assert_eq!(
        code.decode().expect("decode the QR").payload,
        uri.as_bytes()
    );
    assert!(codes.next().is_none());
}
