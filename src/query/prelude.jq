# Formatters that jq provides and the jaq libraries leave to the jaq CLI.
# Strings, numbers, booleans, and null are allowed in a row, as in jq.
def __row_cell(quote):
  if type == "string" then quote
  elif type == "null" then ""
  elif type == "array" or type == "object" then error("\(type) (\(tojson)) is not valid in a csv row")
  else tojson
  end;
def __row(sep; quote):
  if type == "array" then map(__row_cell(quote)) | join(sep)
  else error("\(type) (\(tojson)) cannot be csv-formatted, only an array can be")
  end;
def @csv: __row(","; "\"" + (split("\"") | join("\"\"")) + "\"");
def @tsv: __row("\t";
  split("\\") | join("\\\\") | split("\t") | join("\\t")
  | split("\n") | join("\\n") | split("\r") | join("\\r"));
