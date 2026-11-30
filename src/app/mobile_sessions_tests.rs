use super::*;

#[test]
fn voice_upload_retries_preserve_audio_and_resume_cached_transcription() {
    let directory = tempfile::tempdir().unwrap();
    let dir = directory.path();
    let upload = |index, bytes: &[u8]| {
        let Request::SaveVoicePart { pcm, .. } =
            Request::voice_part([8; 16], index, bytes).unwrap()
        else {
            unreachable!()
        };
        voice_part(dir, index, Some(pcm)).unwrap()
    };
    assert!(matches!(
        voice_part(dir, 2, None).unwrap(),
        Response::VoicePartMissing
    ));
    for _ in 0..2 {
        assert!(matches!(upload(2, &[1, 2, 3, 4]), Response::VoicePartSaved));
    }
    assert!(matches!(upload(2, &[0, 0]), Response::Rejected(_)));
    assert_eq!(
        fs::read(dir.join("2.wav")).unwrap(),
        link::pcm_wav(&[1, 2, 3, 4])
    );
    fs::write(dir.join("2.txt"), "already transcribed").unwrap();
    assert!(
        matches!(voice_part(dir, 2, None).unwrap(), Response::Dictated {text} if text == "already transcribed")
    );
}
