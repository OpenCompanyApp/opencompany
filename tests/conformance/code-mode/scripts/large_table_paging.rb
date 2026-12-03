table = app.tables.list.find { |entry| entry["name"] == "Signups" }
offset = 0
count = 0
total = 0
loop do
  page = app.tables.get_rows(table_id: table["id"], limit: 100, offset: offset)
  count += page.count { |row| row["Status"] == "churned" }
  total += page.size
  break if page.size < 100
  offset += 100
end
[count, total]
