use super::*;

#[test]
fn a_missing_record_differs_from_a_corrupt_one() {
    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("saved");
    assert_eq!(read::<u32>(&file).unwrap(), None);
    for bytes in [&[][..], &[0x19, 0], &[1, 2]] {
        fs::write(&file, bytes).unwrap();
        assert_eq!(
            read::<u32>(&file).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }
}

#[test]
fn failed_replacement_keeps_the_last_complete_record() {
    struct Interrupted;
    impl Encode<()> for Interrupted {
        fn encode<W: minicbor::encode::Write>(
            &self,
            encoder: &mut minicbor::Encoder<W>,
            _: &mut (),
        ) -> Result<(), minicbor::encode::Error<W::Error>> {
            encoder.bytes(&[0; 16_384])?;
            Err(minicbor::encode::Error::message("interrupted"))
        }
    }

    let root = tempfile::tempdir().unwrap();
    let file = root.path().join("saved");
    write_synced(&file, "first").unwrap();
    assert!(write(&file, &Interrupted).is_err());
    assert_eq!(read::<String>(&file).unwrap().as_deref(), Some("first"));
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 1);
}
