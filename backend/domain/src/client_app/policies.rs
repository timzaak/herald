use crate::authentication::Identity;
use crate::common::entities::app_errors::CoreError;
use crate::realm::Realm;

pub trait ClientAppPolicy: Send + Sync {
    fn can_list_client_apps(
        &self,
        identity: &Identity,
        realm: &Realm,
    ) -> impl Future<Output = Result<bool, CoreError>> + Send;

    fn can_view_client_app(
        &self,
        identity: &Identity,
        realm: &Realm,
        client_id: &str,
    ) -> impl Future<Output = Result<bool, CoreError>> + Send;

    fn can_create_client_app(
        &self,
        identity: &Identity,
        realm: &Realm,
    ) -> impl Future<Output = Result<bool, CoreError>> + Send;

    fn can_update_client_app(
        &self,
        identity: &Identity,
        realm: &Realm,
    ) -> impl Future<Output = Result<bool, CoreError>> + Send;

    fn can_delete_client_app(
        &self,
        identity: &Identity,
        realm: &Realm,
    ) -> impl Future<Output = Result<bool, CoreError>> + Send;
}
