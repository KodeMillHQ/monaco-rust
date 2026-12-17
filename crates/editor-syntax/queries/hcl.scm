; Highlight query for the tree-sitter-hcl grammar (Terraform and other HCL).

(comment) @comment

[(null_lit) (bool_lit)] @constant.builtin
(numeric_lit) @number

[(quoted_template_start) (quoted_template_end) (template_literal)
 (heredoc_start) (heredoc_identifier)] @string

[(template_interpolation_start) (template_interpolation_end)
 (template_directive_start) (template_directive_end)] @punctuation.special

; resource "aws_instance" "web" { ... } -> `resource` is the block type
(block . (identifier) @keyword)
(attribute (identifier) @property)
(object_elem key: (expression (variable_expr (identifier) @property)))
(function_call (identifier) @function)
(get_attr (identifier) @property)
(variable_expr (identifier) @variable)

["if" "else" "endif" "for" "endfor" "in"] @keyword

["!" "*" "/" "%" "+" "-" "<" "<=" ">" ">=" "==" "!=" "&&" "||" "=>" "?" ":" "="] @operator

["{" "}" "[" "]" "(" ")" "," "."] @punctuation.delimiter
