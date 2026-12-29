(message_name (identifier) @definition.class)

(enum_name (identifier) @definition.class)

(service_name (identifier) @definition.class)

(rpc_name (identifier) @definition.function)

(enum_variant_name (identifier) @definition.constant)

(field_name (identifier) @definition.constant)

; Scopes shown in the breadcrumbs
(message (message_name) @name) @scope

(enum (enum_name) @name) @scope

(service (service_name) @name) @scope

(rpc (rpc_name) @name) @scope
