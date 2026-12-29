use super::super::{
    Delivery, MAX_PROMPT_BYTES, MachineSessionId, Rejection, RemoteRequest, Request, SubmitTarget,
    tests::jpeg_payload, wire,
};
use super::*;
use crate::DeviceKey;

#[test]
fn uploads_share_one_binary_format_for_storage_and_submission() {
    let owner = DeviceKey::generate().public();
    let jpeg = jpeg_payload(40);
    let image = Upload::Image(ImageAttachment::jpeg(&jpeg).expect("jpeg"));
    let text = Upload::File(FileUpload::new("notes", b"text").expect("text"));
    let Upload::Image(ref picture) = image else {
        panic!("saved JPEG")
    };
    assert_eq!(picture.bytes(), jpeg);
    for original in [image, text] {
        assert!(!original.inline());
        let mut item = original.clone();
        assert!(item.toggle_inline());
        let bytes = minicbor::to_vec(&item).expect("encode upload");
        let mut saved: Upload = minicbor::decode(&bytes).expect("decode upload");
        assert!(saved.inline());
        let request = RemoteRequest::Submit {
            target: SubmitTarget::Session(MachineSessionId::new(owner, 1)),
            id: [1; 16],
            mode: Delivery::Queue,
            text: String::new(),
            attachments: vec![saved.clone()],
        };
        let wire = wire::encode_remote(owner, &request).expect("encode attachment");
        let Request::Submit { attachments, .. } =
            wire::decode_request(&wire).expect("decode attachment")
        else {
            panic!("submission")
        };
        assert!(attachments == [saved.clone()]);
        assert!(saved.toggle_inline() && saved == original);
    }
}

#[test]
fn stored_uploads_reject_invalid_images_and_inline_binary_files() {
    let mut image = minicbor::to_vec(Upload::Image(
        ImageAttachment::jpeg(&jpeg_payload(16)).expect("fixture JPEG"),
    ))
    .expect("encode JPEG");
    let marker = image
        .windows(2)
        .position(|pair| pair == [0xff, 0xd8])
        .expect("JPEG marker");
    image[marker] = 0;
    assert!(crate::storage::decode::<Upload>(&image).is_err());
    let mut file = Upload::File(FileUpload::new("notes", b"valid-text").expect("fixture file"));
    assert!(file.toggle_inline());
    let mut bytes = minicbor::to_vec(file).expect("encode file");
    let text = bytes
        .windows(10)
        .position(|data| data == b"valid-text")
        .expect("file contents");
    bytes[text] = 0;
    assert!(crate::storage::decode::<Upload>(&bytes).is_err());
}

#[test]
fn image_attachment_rejects_invalid_or_oversize_data() {
    assert!(ImageAttachment::jpeg(b"not a jpeg").is_none());
    assert!(ImageAttachment::jpeg(&jpeg_payload(MAX_IMAGE_BYTES + 1)).is_none());
    let bytes = jpeg_payload(MAX_IMAGE_BYTES);
    let attachment = ImageAttachment::jpeg(&bytes).expect("construct maximum-size JPEG attachment");
    assert_eq!(attachment.bytes(), bytes);
}

#[test]
fn submission_accepts_two_full_binary_files_and_rejects_invalid_shapes() {
    let mut owner = DeviceKey::generate().public();
    let session = |id| MachineSessionId::new(owner, id);
    let submit = |target, attachments| RemoteRequest::Submit {
        target,
        id: [1; 16],
        mode: Delivery::Queue,
        text: "x".repeat(MAX_PROMPT_BYTES),
        attachments,
    };
    assert!(FileUpload::new("oversized", &vec![0; MAX_FILE_BYTES + 1]).is_none());
    let file =
        Upload::File(FileUpload::new("log", &vec![0xff; MAX_FILE_BYTES]).expect("full file"));
    let request = submit(SubmitTarget::Draft(session(-1)), vec![file.clone(), file]);
    let frame = wire::encode_remote(owner, &request).expect("encode two full files");
    assert!(frame.len() < 2 * MAX_FILE_BYTES + MAX_PROMPT_BYTES + 128);
    let Request::Submit { attachments, .. } =
        wire::decode_request(&frame).expect("decode two full files")
    else {
        panic!("expected submission");
    };
    assert_eq!(attachments.len(), 2);

    let small = Upload::File(FileUpload::new("a", &[1]).expect("small file"));
    for request in [
        submit(SubmitTarget::Draft(session(i64::MIN)), vec![]),
        submit(SubmitTarget::Draft(session(7)), vec![]),
        submit(SubmitTarget::Session(session(0)), vec![]),
        submit(SubmitTarget::Session(session(-3)), vec![]),
        submit(SubmitTarget::Session(session(1)), vec![small; 3]),
        RemoteRequest::SaveVoicePart {
            id: [1; 16],
            index: 0,
            pcm: vec![1],
        },
        RemoteRequest::SaveVoicePart {
            id: [1; 16],
            index: 0,
            pcm: vec![0; VOICE_PART_BYTES + 2],
        },
    ] {
        assert!(wire::encode_remote(owner, &request).is_err());
        let frame = minicbor::to_vec_with(request, &mut owner).expect("encode invalid fixture");
        assert!(matches!(
            wire::decode_request(&frame),
            Err(Rejection::InvalidRequest)
        ));
    }
}

#[test]
fn full_voice_part_fits_the_wire_and_round_trips() {
    let owner = DeviceKey::generate().public();
    let audio = vec![42; VOICE_PART_BYTES];
    let request =
        RemoteRequest::voice_part([7; 16], 17, &audio).expect("build a full voice-part request");
    let frame = wire::encode_remote(owner, &request).expect("encode voice part");
    assert!(frame.len() <= request.wire_limit() && frame.len() < audio.len() + 40);
    let Request::SaveVoicePart { pcm, index: 17, .. } =
        wire::decode_request(&frame).expect("decode voice part")
    else {
        panic!("expected voice part")
    };
    assert_eq!(pcm, audio);
    assert!(Request::voice_part([7; 16], 18, &vec![0; VOICE_PART_BYTES + 2]).is_err());
}
