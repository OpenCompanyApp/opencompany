table = app.tables.list.find { |entry| entry["name"] == "Deals" }
project = app.lists.projects.find { |entry| entry["title"] == "Follow ups" }
matches = app.tables.get_rows(table_id: table["id"], limit: 100).select do |row|
  row["Stage"] == "negotiation" && row["Owner"] == "Sam"
end
matches.map do |row|
  app.lists.create_item(parent_id: project["id"], title: "Follow up: #{row["Company"]}")["title"]
end.sort
