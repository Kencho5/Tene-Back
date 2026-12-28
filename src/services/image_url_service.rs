use aws_sdk_s3 as s3;
use aws_sdk_s3::presigning::PresigningConfig;
use std::time::Duration;

pub async fn put_object_url(
    client: &s3::Client,
    bucket: &str,
    object: &str,
    content_type: &str,
    cache_control: &str,
    expires_in: u64,
) -> Result<String, s3::Error> {
    let expires_in: std::time::Duration = Duration::from_secs(expires_in);
    let expires_in: s3::presigning::PresigningConfig =
        PresigningConfig::expires_in(expires_in).unwrap();

    let presigned_request = client
        .put_object()
        .bucket(bucket)
        .key(object)
        .content_type(content_type)
        .cache_control(cache_control)
        .presigned(expires_in)
        .await?;

    Ok(presigned_request.uri().into())
}

pub async fn put_object_bytes(
    client: &s3::Client,
    bucket: &str,
    key: &str,
    content_type: &str,
    cache_control: &str,
    bytes: Vec<u8>,
) -> Result<(), s3::Error> {
    client
        .put_object()
        .bucket(bucket)
        .key(key)
        .content_type(content_type)
        .cache_control(cache_control)
        .body(bytes.into())
        .send()
        .await?;

    Ok(())
}

pub async fn get_object_url(
    client: &s3::Client,
    bucket: &str,
    object: &str,
    download_name: Option<&str>,
    expires_in: u64,
) -> Result<String, s3::Error> {
    let config = PresigningConfig::expires_in(Duration::from_secs(expires_in)).unwrap();

    let mut request = client.get_object().bucket(bucket).key(object);
    if let Some(name) = download_name {
        let encoded: String = name
            .bytes()
            .map(|b| {
                if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
                    (b as char).to_string()
                } else {
                    format!("%{:02X}", b)
                }
            })
            .collect();
        request = request.response_content_disposition(format!(
            "inline; filename*=UTF-8''{}",
            encoded
        ));
    }

    let presigned_request = request.presigned(config).await?;
    Ok(presigned_request.uri().into())
}

pub async fn get_object_bytes(
    client: &s3::Client,
    bucket: &str,
    key: &str,
) -> Result<Option<Vec<u8>>, Box<dyn std::error::Error + Send + Sync>> {
    let object = match client.get_object().bucket(bucket).key(key).send().await {
        Ok(object) => object,
        Err(e) if e.as_service_error().is_some_and(|s| s.is_no_such_key()) => return Ok(None),
        Err(e) => return Err(e.into()),
    };
    let bytes = object.body.collect().await?;
    Ok(Some(bytes.to_vec()))
}

pub async fn delete_single_object(
    client: &s3::Client,
    bucket: &str,
    key: &str,
) -> Result<(), s3::Error> {
    client
        .delete_object()
        .bucket(bucket)
        .key(key)
        .send()
        .await?;

    Ok(())
}

pub async fn delete_objects_by_prefix(
    client: &s3::Client,
    bucket: &str,
    prefix: &str,
) -> Result<usize, s3::Error> {
    let mut objects_to_delete = Vec::new();

    let mut continuation_token: Option<String> = None;

    loop {
        let mut list_request = client.list_objects_v2().bucket(bucket).prefix(prefix);

        if let Some(token) = continuation_token {
            list_request = list_request.continuation_token(token);
        }

        let response = list_request.send().await?;

        if let Some(contents) = response.contents {
            for object in contents {
                if let Some(key) = object.key {
                    objects_to_delete.push(key);
                }
            }
        }

        if !response.is_truncated.unwrap_or(false) {
            break;
        }

        continuation_token = response.next_continuation_token;
    }

    if objects_to_delete.is_empty() {
        return Ok(0);
    }

    let delete_count = objects_to_delete.len();

    for key in objects_to_delete {
        client
            .delete_object()
            .bucket(bucket)
            .key(key)
            .send()
            .await?;
    }

    Ok(delete_count)
}
