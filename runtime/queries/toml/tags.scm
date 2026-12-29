(table "[" (bare_key) @definition.section "]")
(table "[" (dotted_key) @definition.section "]")

; Scopes shown in the breadcrumbs
(table . "[" . (_) @name) @scope

(table_array_element . "[[" . (_) @name) @scope
