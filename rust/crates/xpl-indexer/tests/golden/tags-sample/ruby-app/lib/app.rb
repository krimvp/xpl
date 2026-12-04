# frozen_string_literal: true
require "json"

VERSION = "1.0"
Limit = 10

module App
  NAME = "app"

  class Queue
    DEFAULT = 5
    attr_reader :jobs

    def initialize(size = DEFAULT)
      @jobs = []
    end

    def push(job)
      @jobs << job
    end

    def self.build(*args)
      new(*args)
    end

    def empty? = @jobs.empty?
    def clear!; @jobs.clear; end
    def size=(value); end
    def ==(other); end
    def [](index); end
    def []=(index, value); end
    def <=>(other); end
    def +(other); end
    def -@; end
    def !; end
    def call(...) = nil

    class << self
      def singleton_helper; end
      attr_accessor :registry
    end

    class Error < StandardError
      def message = "queue error"
    end

    private

    def secret; end

    protected def guarded; end
  end

  module Helpers
    def self.included(base); end
    def help; end
    module_function
    def util; end
  end

  class Worker < Queue::Error
    include Helpers
    def run
      def nested_method; end
      queue = Queue.new
      def queue.special; end
    end
  end
end

class App::Queue
  def reopened; end
  REOPENED = 1
end

class App::Queue::Error
  def again; end
end

module App::Helpers::Deep
  def deep; end
  class Inner; end
end

class App::Missing::Thing
  def never; end
  CONSTANT = 1
  class Child; end
end
def after_missing; end

module Unknown::Namespace
  def lost; end
end

class ::Rooted
  def rooted; end
end

class ::App::Worker
  def rooted_reopen; end
end

App::LATE = 1
App::Queue::LATER = 2
::TOP = 3
App::Nope::X = 4
::App::ROOTED = 5
Unknown::Y = 6
app = App
app::Dynamic = 7
App::Queue.build::Z = 8

module Outer
  class Inner; end
  class Inner::Deep
    def deep; end
  end
  class Outer::Inner
    def not_resolved_lexically; end
  end
  Inner::CONST = 1
  module Sibling; end
  class Sibling::Kid < Inner
    X = 1
  end
end

def top_level(a, b = 1, *rest, key:, **opts, &block)
end

def obj.singleton; end
def self.on_main; end
def App.on_app; end

Struct.new(:a) do
  def in_block; end
end

Point = Struct.new(:x, :y)
C ||= 3
D += 1
a::E = 1
