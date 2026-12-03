table = app.tables.list.find { |entry| entry["name"] == "Signups" }
row = app.tables.search_rows(table_id: table["id"], search: "user13@example.com").first
app.tables.update_row(row_id: row["_id"], data: {"Status" => "churned"})
app.tables.search_rows(table_id: table["id"], search: "user13@example.com").first["Status"]
