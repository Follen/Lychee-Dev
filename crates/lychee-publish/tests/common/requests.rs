macro_rules! publish_request {
    ($platform:ident $action:ident $resource:ident,
     op: $op:expr, project: $project:expr, $(id: $id:expr,)? $(file: $file:expr,)?
     metadata: $metadata:expr $(,)?) => {
        lychee_publish::PublishRequest {
            op_id: $op, platform: lychee_publish::PlatformId::$platform, action: lychee_publish::Action::$action,
            target: lychee_publish::Target {
                project: $project, resource: lychee_publish::Resource::$resource, id: publish_request!(@option $($id)?),
            },
            artifact: publish_request!(@option $($file)?), backup_output: None, metadata: $metadata,
        }
    };
    (@option $value:expr) => { Some($value) };
    (@option) => { None };
}
