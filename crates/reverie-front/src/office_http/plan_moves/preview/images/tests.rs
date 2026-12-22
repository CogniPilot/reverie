use super::*;

fn image(digit: u8, client: char) -> Image {
    Image::new(
        format!("sha256:{digit:064x}"),
        client.to_string().repeat(64),
    )
    .unwrap()
}

#[test]
fn a_preview_needs_a_matching_worker_client_and_an_admitted_source_image() {
    let installed = image(1, 'a');
    let fallback = image(2, 'a');
    let other_client = image(3, 'b');
    let previously_admitted = vec![image(4, 'a').image_id().to_owned()];
    assert!(compatible(&fallback, &installed, &[], installed.image_id()));
    assert!(compatible(&fallback, &installed, &[], fallback.image_id()));
    assert!(compatible(
        &fallback,
        &installed,
        &previously_admitted,
        &previously_admitted[0]
    ));
    assert!(!compatible(
        &fallback,
        &installed,
        &[],
        &previously_admitted[0]
    ));
    assert!(!compatible(
        &other_client,
        &installed,
        &previously_admitted,
        installed.image_id()
    ));
}
