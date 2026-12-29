(function_declarator
  declarator: [(identifier) (field_identifier)] @definition.function)

(preproc_function_def name: (identifier) @definition.function)

(preproc_def name: (identifier) @definition.constant)

(type_definition
  declarator: (type_identifier) @definition.type)

(struct_specifier
  name: (type_identifier) @definition.struct)

(enum_specifier
  name: (type_identifier) @definition.enum)

(union_specifier
  name: (type_identifier) @definition.struct)

; Scopes shown in the breadcrumbs
(function_definition
  declarator: [
    (function_declarator declarator: (_) @name)
    (pointer_declarator (function_declarator declarator: (_) @name))
    (pointer_declarator
      (pointer_declarator (function_declarator declarator: (_) @name)))
  ]) @scope

(struct_specifier name: (_) @name body: (_)) @scope

(union_specifier name: (_) @name body: (_)) @scope

(enum_specifier name: (_) @name body: (_)) @scope
