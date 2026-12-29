(struct_declaration
  name: (identifier) @definition.struct)

(function_declaration
  name: (identifier) @definition.function)

(global_variable_declaration
  (variable_declaration
    (variable_identifier_declaration
      name: (identifier) @definition.constant)))

; Scopes shown in the breadcrumbs
(struct_declaration name: (_) @name) @scope

(function_declaration name: (_) @name) @scope
