//! Documents go straight to object storage: the API issues a short-lived,
//! size-capped upload grant, confirms the stored object, and queues extraction.
//! A hosted demo has no route from the browser to storage, so there the two
//! `content` routes carry the file through the API instead. Every route here is
//! a contract: the session policy, role restriction and rate limits run before
//! the body is read, and the PDF body of `send_content` is capped by its
//! contract (`SEND_CONTENT_MAX_BYTES`).
use crate::{
    api::policy::CurrentUser,
    domain::schemas::{
        IdPath,
        applications::IdempotencyHeaders,
        documents::{DocumentAccepted, DownloadGrant, NewDocument, UploadGrant},
    },
    error::AppError,
    registrations::AppState,
};
use forklaunch_axum::native::{EndpointError, State};
use forklaunch_core::contract::endpoint::{NoFields, RequestFields};

type ById<B> = RequestFields<B, NoFields, NoFields, IdPath>;

pub async fn request_upload(
    State(state): State<AppState>,
    user: CurrentUser,
    request: RequestFields<NewDocument, NoFields, IdempotencyHeaders, IdPath>,
) -> Result<UploadGrant, EndpointError> {
    state
        .documents
        .request_upload(
            &user,
            &request.path.id,
            request.body,
            request.headers.idempotency_key.into_option(),
        )
        .await
        .map_err(AppError::into_endpoint)
}
pub async fn complete_upload(
    State(state): State<AppState>,
    user: CurrentUser,
    request: ById<()>,
) -> Result<DocumentAccepted, EndpointError> {
    state.documents.complete_upload(&user, &request.path.id).await.map_err(AppError::into_endpoint)
}
pub async fn download_document(
    State(state): State<AppState>,
    user: CurrentUser,
    request: ById<()>,
) -> Result<DownloadGrant, EndpointError> {
    state.documents.download(&user, &request.path.id).await.map_err(AppError::into_endpoint)
}
/// `PUT /api/documents/{id}/content` with the PDF as the body. Hosted demo
/// only; elsewhere the service answers 404.
pub async fn send_content(
    State(state): State<AppState>,
    user: CurrentUser,
    request: ById<Vec<u8>>,
) -> Result<DocumentAccepted, EndpointError> {
    state
        .documents
        .receive_content(&user, &request.path.id, request.body)
        .await
        .map_err(AppError::into_endpoint)
}
pub async fn read_content(
    State(state): State<AppState>,
    user: CurrentUser,
    request: ById<()>,
) -> Result<Vec<u8>, EndpointError> {
    state.documents.read_content(&user, &request.path.id).await.map_err(AppError::into_endpoint)
}

#[forklaunch_core::contract::api]
pub mod contract {
    use crate::domain::schemas::{
        IdPath,
        applications::IdempotencyHeaders,
        documents::{DocumentAccepted, DownloadGrant, NewDocument, UploadGrant},
    };
    use forklaunch_core::contract::{
        HttpMethod, MediaType, RbacConfig,
        endpoint::{BinaryBody, Endpoint, EndpointBody, Fields, JsonBody, NoBody, NoFields},
    };

    fn roles<I: EndpointBody, O: EndpointBody>(
        endpoint: Endpoint<I, O>,
        allowed: &[&str],
    ) -> Endpoint<I, O> {
        Endpoint::from_contract(endpoint.into_contract().with_rbac(RbacConfig {
            allowed_roles: allowed.iter().map(|role| (*role).to_owned()).collect(),
            ..RbacConfig::default()
        }))
        .expect("valid role restriction")
    }

    #[access(Protected)]
    pub fn request_upload() -> Endpoint<
        Fields<JsonBody<NewDocument>, NoFields, IdempotencyHeaders, IdPath>,
        JsonBody<UploadGrant>,
    > {
        roles(
            Endpoint::new(
                "Request Document Upload",
                "Issue a grant to upload one PDF (20 MB at most) directly to object storage; an Idempotency-Key header makes retries safe",
                HttpMethod::Post,
                "/api/applications/:id/documents",
                201,
            )
            .expect("valid request upload endpoint"),
            &["relationship_manager"],
        )
    }
    #[access(Protected)]
    pub fn complete_upload()
    -> Endpoint<Fields<NoBody, NoFields, NoFields, IdPath>, JsonBody<DocumentAccepted>> {
        roles(
            Endpoint::new(
                "Complete Document Upload",
                "Confirm the stored file is a PDF within the size limit and queue figure extraction",
                HttpMethod::Post,
                "/api/documents/:id/complete",
                200,
            )
            .expect("valid complete upload endpoint"),
            &["relationship_manager"],
        )
    }
    #[access(Protected)]
    pub fn download_document()
    -> Endpoint<Fields<NoBody, NoFields, NoFields, IdPath>, JsonBody<DownloadGrant>> {
        roles(
            Endpoint::new(
                "Download Document",
                "Issue a short-lived download link; the download is audited",
                HttpMethod::Post,
                "/api/documents/:id/download-url",
                200,
            )
            .expect("valid download endpoint"),
            &["relationship_manager", "credit_officer"],
        )
    }
    /// Largest PDF `send_content` reads: the hosted demo's upload limit
    /// (`config::HOSTED_DEMO_MAX_UPLOAD_BYTES`; `http.rs` checks they agree).
    pub const SEND_CONTENT_MAX_BYTES: usize = 4 * 1024 * 1024;

    #[access(Protected)]
    pub fn send_content()
    -> Endpoint<Fields<BinaryBody, NoFields, NoFields, IdPath>, JsonBody<DocumentAccepted>> {
        type SendContent =
            Endpoint<Fields<BinaryBody, NoFields, NoFields, IdPath>, JsonBody<DocumentAccepted>>;
        let endpoint: SendContent = roles(
            Endpoint::new(
                "Send Document Content",
                "Hosted demo only: send the PDF (4 MB at most) for an upload grant through the API",
                HttpMethod::Put,
                "/api/documents/:id/content",
                200,
            )
            .expect("valid send content endpoint"),
            &["relationship_manager"],
        );
        // The body limit and media are set after the role restriction, which
        // rebuilds the endpoint from its default contract.
        let mut route = endpoint.into_contract();
        route.options.body_parser.raw_wire.limit_bytes = SEND_CONTENT_MAX_BYTES;
        SendContent::from_contract(route)
            .and_then(|endpoint| endpoint.with_request_media(MediaType::Pdf))
            .expect("PDF request body of at most 4 MB")
    }
    #[access(Protected)]
    pub fn read_content() -> Endpoint<Fields<NoBody, NoFields, NoFields, IdPath>, BinaryBody> {
        roles(
            Endpoint::new(
                "Read Document Content",
                "Hosted demo only: the stored PDF itself; the download is audited",
                HttpMethod::Get,
                "/api/documents/:id/content",
                200,
            )
            .expect("valid read content endpoint"),
            &["relationship_manager", "credit_officer"],
        )
        // Media and fixed headers are declared after the role restriction,
        // which rebuilds the endpoint from its default contract.
        .with_response_media(MediaType::Pdf)
        .and_then(|endpoint| endpoint.with_response_header("content-disposition", "attachment"))
        .expect("PDF attachment response")
    }
}
