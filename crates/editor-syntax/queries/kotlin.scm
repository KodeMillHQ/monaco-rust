; Highlight query for the tree-sitter-kotlin-ng grammar.

[(line_comment) (block_comment) (shebang)] @comment

[(string_literal) (multiline_string_literal) (character_literal)] @string
(escape_sequence) @string.escape
[(number_literal) (float_literal)] @number

((identifier) @constant.builtin
  (#match? @constant.builtin "^(true|false|null)$"))

(package_header (qualified_identifier) @namespace)
(import (qualified_identifier) @namespace)

(class_declaration name: (identifier) @type)
(object_declaration name: (identifier) @type)
(type_alias type: (identifier) @type)
(user_type (identifier) @type)

(function_declaration name: (identifier) @function)
(call_expression (identifier) @function)
(call_expression (navigation_expression (identifier) @function .))

(parameter (identifier) @parameter)
(class_parameter (identifier) @parameter)

(annotation) @attribute
; the name inside would otherwise read as a type (inner captures win)
(annotation (user_type (identifier) @attribute))
(label) @label

[(this_expression) (super_expression)] @keyword

["abstract" "actual" "annotation" "as" "as?" "by" "catch" "class" "companion"
 "const" "constructor" "crossinline" "data" "delegate" "do" "dynamic" "else"
 "enum" "expect" "external" "final" "finally" "for" "fun" "get" "if" "import"
 "in" "infix" "init" "inline" "inner" "interface" "internal" "is" "lateinit"
 "noinline" "object" "open" "operator" "out" "override" "package" "private"
 "protected" "public" "return" "return@" "sealed" "set" "suspend" "tailrec"
 "this" "throw" "try" "typealias" "val" "var" "vararg" "when" "where" "while"] @keyword

["!" "!!" "!=" "!==" "%" "%=" "&&" "*" "*=" "+" "++" "+=" "-" "--" "-=" "->"
 "." ".." "..<" "/" "/=" "<" "<=" "=" "==" "===" ">" ">=" "?" "?." "?:" "::"
 "||" "!in" "!is"] @operator

["(" ")" "[" "]" "{" "}" "," ";" ":"] @punctuation.delimiter
