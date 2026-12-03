app.docs.search(query: "refund", mode: "keyword")["results"].map { |doc| doc["title"] }.sort
