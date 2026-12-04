# A module, a class, a subclass, a constant and non-ASCII names.
module Edge
  VERSION = "0.0.0"

  class Größe
    LIMIT = 10
    attr_reader :wert

    def initialize(wert)
      @wert = wert
    end

    def name; s = "日本語😀"; s + @wert.to_s; end

    def self.build(wert)
      new(wert)
    end
  end

  class Special < Größe
    def name
      "★ " + super
    end
  end

  def self.run
    Special.build(1).name
  end
end

class Edge::Outside
  def call
    Edge.run
  end
end
