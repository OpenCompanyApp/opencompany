table = app.tables.list.find { |entry| entry["name"] == "Deals" }
rows = app.tables.get_rows(table_id: table["id"], limit: 100)
sums = Hash.new(0)
rows.each do |row|
  if ["proposal", "negotiation"].include?(row["Stage"])
    sums[row["Owner"]] += row["Amount"]
  end
end
sums.sort_by { |owner, sum| -sum }
