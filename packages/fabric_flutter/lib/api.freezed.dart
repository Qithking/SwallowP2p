// GENERATED CODE - DO NOT MODIFY BY HAND
// coverage:ignore-file
// ignore_for_file: type=lint
// ignore_for_file: unused_element, deprecated_member_use, deprecated_member_use_from_same_package, use_function_type_syntax_for_parameters, unnecessary_const, avoid_init_to_null, invalid_override_different_default_values_named, prefer_expression_function_bodies, annotate_overrides, invalid_annotation_target, unnecessary_question_mark

part of 'api.dart';

// **************************************************************************
// FreezedGenerator
// **************************************************************************

// dart format off
T _$identity<T>(T value) => value;
/// @nodoc
mixin _$NodeEventDto {





@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is NodeEventDto);
}


@override
int get hashCode => runtimeType.hashCode;

@override
String toString() {
  return 'NodeEventDto()';
}


}

/// @nodoc
class $NodeEventDtoCopyWith<$Res>  {
$NodeEventDtoCopyWith(NodeEventDto _, $Res Function(NodeEventDto) __);
}


/// Adds pattern-matching-related methods to [NodeEventDto].
extension NodeEventDtoPatterns on NodeEventDto {
/// A variant of `map` that fallback to returning `orElse`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeMap<TResult extends Object?>({TResult Function( NodeEventDto_PeerConnected value)?  peerConnected,TResult Function( NodeEventDto_PeerDisconnected value)?  peerDisconnected,TResult Function( NodeEventDto_StreamInbound value)?  streamInbound,TResult Function( NodeEventDto_Violation value)?  violation,TResult Function( NodeEventDto_SessionClosed value)?  sessionClosed,TResult Function( NodeEventDto_AddressChanged value)?  addressChanged,TResult Function( NodeEventDto_PeerVerified value)?  peerVerified,required TResult orElse(),}){
final _that = this;
switch (_that) {
case NodeEventDto_PeerConnected() when peerConnected != null:
return peerConnected(_that);case NodeEventDto_PeerDisconnected() when peerDisconnected != null:
return peerDisconnected(_that);case NodeEventDto_StreamInbound() when streamInbound != null:
return streamInbound(_that);case NodeEventDto_Violation() when violation != null:
return violation(_that);case NodeEventDto_SessionClosed() when sessionClosed != null:
return sessionClosed(_that);case NodeEventDto_AddressChanged() when addressChanged != null:
return addressChanged(_that);case NodeEventDto_PeerVerified() when peerVerified != null:
return peerVerified(_that);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// Callbacks receives the raw object, upcasted.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case final Subclass2 value:
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult map<TResult extends Object?>({required TResult Function( NodeEventDto_PeerConnected value)  peerConnected,required TResult Function( NodeEventDto_PeerDisconnected value)  peerDisconnected,required TResult Function( NodeEventDto_StreamInbound value)  streamInbound,required TResult Function( NodeEventDto_Violation value)  violation,required TResult Function( NodeEventDto_SessionClosed value)  sessionClosed,required TResult Function( NodeEventDto_AddressChanged value)  addressChanged,required TResult Function( NodeEventDto_PeerVerified value)  peerVerified,}){
final _that = this;
switch (_that) {
case NodeEventDto_PeerConnected():
return peerConnected(_that);case NodeEventDto_PeerDisconnected():
return peerDisconnected(_that);case NodeEventDto_StreamInbound():
return streamInbound(_that);case NodeEventDto_Violation():
return violation(_that);case NodeEventDto_SessionClosed():
return sessionClosed(_that);case NodeEventDto_AddressChanged():
return addressChanged(_that);case NodeEventDto_PeerVerified():
return peerVerified(_that);}
}
/// A variant of `map` that fallback to returning `null`.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case final Subclass value:
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? mapOrNull<TResult extends Object?>({TResult? Function( NodeEventDto_PeerConnected value)?  peerConnected,TResult? Function( NodeEventDto_PeerDisconnected value)?  peerDisconnected,TResult? Function( NodeEventDto_StreamInbound value)?  streamInbound,TResult? Function( NodeEventDto_Violation value)?  violation,TResult? Function( NodeEventDto_SessionClosed value)?  sessionClosed,TResult? Function( NodeEventDto_AddressChanged value)?  addressChanged,TResult? Function( NodeEventDto_PeerVerified value)?  peerVerified,}){
final _that = this;
switch (_that) {
case NodeEventDto_PeerConnected() when peerConnected != null:
return peerConnected(_that);case NodeEventDto_PeerDisconnected() when peerDisconnected != null:
return peerDisconnected(_that);case NodeEventDto_StreamInbound() when streamInbound != null:
return streamInbound(_that);case NodeEventDto_Violation() when violation != null:
return violation(_that);case NodeEventDto_SessionClosed() when sessionClosed != null:
return sessionClosed(_that);case NodeEventDto_AddressChanged() when addressChanged != null:
return addressChanged(_that);case NodeEventDto_PeerVerified() when peerVerified != null:
return peerVerified(_that);case _:
  return null;

}
}
/// A variant of `when` that fallback to an `orElse` callback.
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return orElse();
/// }
/// ```

@optionalTypeArgs TResult maybeWhen<TResult extends Object?>({TResult Function( String peerId)?  peerConnected,TResult Function( String peerId)?  peerDisconnected,TResult Function( String peerId,  String proto)?  streamInbound,TResult Function( String peerId,  String kind,  int count)?  violation,TResult Function( String peerId,  String proto,  String reason,  BigInt bytesTx,  BigInt bytesRx)?  sessionClosed,TResult Function( List<String> addrs)?  addressChanged,TResult Function( String peerId)?  peerVerified,required TResult orElse(),}) {final _that = this;
switch (_that) {
case NodeEventDto_PeerConnected() when peerConnected != null:
return peerConnected(_that.peerId);case NodeEventDto_PeerDisconnected() when peerDisconnected != null:
return peerDisconnected(_that.peerId);case NodeEventDto_StreamInbound() when streamInbound != null:
return streamInbound(_that.peerId,_that.proto);case NodeEventDto_Violation() when violation != null:
return violation(_that.peerId,_that.kind,_that.count);case NodeEventDto_SessionClosed() when sessionClosed != null:
return sessionClosed(_that.peerId,_that.proto,_that.reason,_that.bytesTx,_that.bytesRx);case NodeEventDto_AddressChanged() when addressChanged != null:
return addressChanged(_that.addrs);case NodeEventDto_PeerVerified() when peerVerified != null:
return peerVerified(_that.peerId);case _:
  return orElse();

}
}
/// A `switch`-like method, using callbacks.
///
/// As opposed to `map`, this offers destructuring.
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case Subclass2(:final field2):
///     return ...;
/// }
/// ```

@optionalTypeArgs TResult when<TResult extends Object?>({required TResult Function( String peerId)  peerConnected,required TResult Function( String peerId)  peerDisconnected,required TResult Function( String peerId,  String proto)  streamInbound,required TResult Function( String peerId,  String kind,  int count)  violation,required TResult Function( String peerId,  String proto,  String reason,  BigInt bytesTx,  BigInt bytesRx)  sessionClosed,required TResult Function( List<String> addrs)  addressChanged,required TResult Function( String peerId)  peerVerified,}) {final _that = this;
switch (_that) {
case NodeEventDto_PeerConnected():
return peerConnected(_that.peerId);case NodeEventDto_PeerDisconnected():
return peerDisconnected(_that.peerId);case NodeEventDto_StreamInbound():
return streamInbound(_that.peerId,_that.proto);case NodeEventDto_Violation():
return violation(_that.peerId,_that.kind,_that.count);case NodeEventDto_SessionClosed():
return sessionClosed(_that.peerId,_that.proto,_that.reason,_that.bytesTx,_that.bytesRx);case NodeEventDto_AddressChanged():
return addressChanged(_that.addrs);case NodeEventDto_PeerVerified():
return peerVerified(_that.peerId);}
}
/// A variant of `when` that fallback to returning `null`
///
/// It is equivalent to doing:
/// ```dart
/// switch (sealedClass) {
///   case Subclass(:final field):
///     return ...;
///   case _:
///     return null;
/// }
/// ```

@optionalTypeArgs TResult? whenOrNull<TResult extends Object?>({TResult? Function( String peerId)?  peerConnected,TResult? Function( String peerId)?  peerDisconnected,TResult? Function( String peerId,  String proto)?  streamInbound,TResult? Function( String peerId,  String kind,  int count)?  violation,TResult? Function( String peerId,  String proto,  String reason,  BigInt bytesTx,  BigInt bytesRx)?  sessionClosed,TResult? Function( List<String> addrs)?  addressChanged,TResult? Function( String peerId)?  peerVerified,}) {final _that = this;
switch (_that) {
case NodeEventDto_PeerConnected() when peerConnected != null:
return peerConnected(_that.peerId);case NodeEventDto_PeerDisconnected() when peerDisconnected != null:
return peerDisconnected(_that.peerId);case NodeEventDto_StreamInbound() when streamInbound != null:
return streamInbound(_that.peerId,_that.proto);case NodeEventDto_Violation() when violation != null:
return violation(_that.peerId,_that.kind,_that.count);case NodeEventDto_SessionClosed() when sessionClosed != null:
return sessionClosed(_that.peerId,_that.proto,_that.reason,_that.bytesTx,_that.bytesRx);case NodeEventDto_AddressChanged() when addressChanged != null:
return addressChanged(_that.addrs);case NodeEventDto_PeerVerified() when peerVerified != null:
return peerVerified(_that.peerId);case _:
  return null;

}
}

}

/// @nodoc


class NodeEventDto_PeerConnected extends NodeEventDto {
  const NodeEventDto_PeerConnected({required this.peerId}): super._();
  

 final  String peerId;

/// Create a copy of NodeEventDto
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$NodeEventDto_PeerConnectedCopyWith<NodeEventDto_PeerConnected> get copyWith => _$NodeEventDto_PeerConnectedCopyWithImpl<NodeEventDto_PeerConnected>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is NodeEventDto_PeerConnected&&(identical(other.peerId, peerId) || other.peerId == peerId));
}


@override
int get hashCode => Object.hash(runtimeType,peerId);

@override
String toString() {
  return 'NodeEventDto.peerConnected(peerId: $peerId)';
}


}

/// @nodoc
abstract mixin class $NodeEventDto_PeerConnectedCopyWith<$Res> implements $NodeEventDtoCopyWith<$Res> {
  factory $NodeEventDto_PeerConnectedCopyWith(NodeEventDto_PeerConnected value, $Res Function(NodeEventDto_PeerConnected) _then) = _$NodeEventDto_PeerConnectedCopyWithImpl;
@useResult
$Res call({
 String peerId
});




}
/// @nodoc
class _$NodeEventDto_PeerConnectedCopyWithImpl<$Res>
    implements $NodeEventDto_PeerConnectedCopyWith<$Res> {
  _$NodeEventDto_PeerConnectedCopyWithImpl(this._self, this._then);

  final NodeEventDto_PeerConnected _self;
  final $Res Function(NodeEventDto_PeerConnected) _then;

/// Create a copy of NodeEventDto
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? peerId = null,}) {
  return _then(NodeEventDto_PeerConnected(
peerId: null == peerId ? _self.peerId : peerId // ignore: cast_nullable_to_non_nullable
as String,
  ));
}


}

/// @nodoc


class NodeEventDto_PeerDisconnected extends NodeEventDto {
  const NodeEventDto_PeerDisconnected({required this.peerId}): super._();
  

 final  String peerId;

/// Create a copy of NodeEventDto
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$NodeEventDto_PeerDisconnectedCopyWith<NodeEventDto_PeerDisconnected> get copyWith => _$NodeEventDto_PeerDisconnectedCopyWithImpl<NodeEventDto_PeerDisconnected>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is NodeEventDto_PeerDisconnected&&(identical(other.peerId, peerId) || other.peerId == peerId));
}


@override
int get hashCode => Object.hash(runtimeType,peerId);

@override
String toString() {
  return 'NodeEventDto.peerDisconnected(peerId: $peerId)';
}


}

/// @nodoc
abstract mixin class $NodeEventDto_PeerDisconnectedCopyWith<$Res> implements $NodeEventDtoCopyWith<$Res> {
  factory $NodeEventDto_PeerDisconnectedCopyWith(NodeEventDto_PeerDisconnected value, $Res Function(NodeEventDto_PeerDisconnected) _then) = _$NodeEventDto_PeerDisconnectedCopyWithImpl;
@useResult
$Res call({
 String peerId
});




}
/// @nodoc
class _$NodeEventDto_PeerDisconnectedCopyWithImpl<$Res>
    implements $NodeEventDto_PeerDisconnectedCopyWith<$Res> {
  _$NodeEventDto_PeerDisconnectedCopyWithImpl(this._self, this._then);

  final NodeEventDto_PeerDisconnected _self;
  final $Res Function(NodeEventDto_PeerDisconnected) _then;

/// Create a copy of NodeEventDto
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? peerId = null,}) {
  return _then(NodeEventDto_PeerDisconnected(
peerId: null == peerId ? _self.peerId : peerId // ignore: cast_nullable_to_non_nullable
as String,
  ));
}


}

/// @nodoc


class NodeEventDto_StreamInbound extends NodeEventDto {
  const NodeEventDto_StreamInbound({required this.peerId, required this.proto}): super._();
  

 final  String peerId;
 final  String proto;

/// Create a copy of NodeEventDto
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$NodeEventDto_StreamInboundCopyWith<NodeEventDto_StreamInbound> get copyWith => _$NodeEventDto_StreamInboundCopyWithImpl<NodeEventDto_StreamInbound>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is NodeEventDto_StreamInbound&&(identical(other.peerId, peerId) || other.peerId == peerId)&&(identical(other.proto, proto) || other.proto == proto));
}


@override
int get hashCode => Object.hash(runtimeType,peerId,proto);

@override
String toString() {
  return 'NodeEventDto.streamInbound(peerId: $peerId, proto: $proto)';
}


}

/// @nodoc
abstract mixin class $NodeEventDto_StreamInboundCopyWith<$Res> implements $NodeEventDtoCopyWith<$Res> {
  factory $NodeEventDto_StreamInboundCopyWith(NodeEventDto_StreamInbound value, $Res Function(NodeEventDto_StreamInbound) _then) = _$NodeEventDto_StreamInboundCopyWithImpl;
@useResult
$Res call({
 String peerId, String proto
});




}
/// @nodoc
class _$NodeEventDto_StreamInboundCopyWithImpl<$Res>
    implements $NodeEventDto_StreamInboundCopyWith<$Res> {
  _$NodeEventDto_StreamInboundCopyWithImpl(this._self, this._then);

  final NodeEventDto_StreamInbound _self;
  final $Res Function(NodeEventDto_StreamInbound) _then;

/// Create a copy of NodeEventDto
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? peerId = null,Object? proto = null,}) {
  return _then(NodeEventDto_StreamInbound(
peerId: null == peerId ? _self.peerId : peerId // ignore: cast_nullable_to_non_nullable
as String,proto: null == proto ? _self.proto : proto // ignore: cast_nullable_to_non_nullable
as String,
  ));
}


}

/// @nodoc


class NodeEventDto_Violation extends NodeEventDto {
  const NodeEventDto_Violation({required this.peerId, required this.kind, required this.count}): super._();
  

 final  String peerId;
 final  String kind;
 final  int count;

/// Create a copy of NodeEventDto
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$NodeEventDto_ViolationCopyWith<NodeEventDto_Violation> get copyWith => _$NodeEventDto_ViolationCopyWithImpl<NodeEventDto_Violation>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is NodeEventDto_Violation&&(identical(other.peerId, peerId) || other.peerId == peerId)&&(identical(other.kind, kind) || other.kind == kind)&&(identical(other.count, count) || other.count == count));
}


@override
int get hashCode => Object.hash(runtimeType,peerId,kind,count);

@override
String toString() {
  return 'NodeEventDto.violation(peerId: $peerId, kind: $kind, count: $count)';
}


}

/// @nodoc
abstract mixin class $NodeEventDto_ViolationCopyWith<$Res> implements $NodeEventDtoCopyWith<$Res> {
  factory $NodeEventDto_ViolationCopyWith(NodeEventDto_Violation value, $Res Function(NodeEventDto_Violation) _then) = _$NodeEventDto_ViolationCopyWithImpl;
@useResult
$Res call({
 String peerId, String kind, int count
});




}
/// @nodoc
class _$NodeEventDto_ViolationCopyWithImpl<$Res>
    implements $NodeEventDto_ViolationCopyWith<$Res> {
  _$NodeEventDto_ViolationCopyWithImpl(this._self, this._then);

  final NodeEventDto_Violation _self;
  final $Res Function(NodeEventDto_Violation) _then;

/// Create a copy of NodeEventDto
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? peerId = null,Object? kind = null,Object? count = null,}) {
  return _then(NodeEventDto_Violation(
peerId: null == peerId ? _self.peerId : peerId // ignore: cast_nullable_to_non_nullable
as String,kind: null == kind ? _self.kind : kind // ignore: cast_nullable_to_non_nullable
as String,count: null == count ? _self.count : count // ignore: cast_nullable_to_non_nullable
as int,
  ));
}


}

/// @nodoc


class NodeEventDto_SessionClosed extends NodeEventDto {
  const NodeEventDto_SessionClosed({required this.peerId, required this.proto, required this.reason, required this.bytesTx, required this.bytesRx}): super._();
  

 final  String peerId;
 final  String proto;
 final  String reason;
 final  BigInt bytesTx;
 final  BigInt bytesRx;

/// Create a copy of NodeEventDto
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$NodeEventDto_SessionClosedCopyWith<NodeEventDto_SessionClosed> get copyWith => _$NodeEventDto_SessionClosedCopyWithImpl<NodeEventDto_SessionClosed>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is NodeEventDto_SessionClosed&&(identical(other.peerId, peerId) || other.peerId == peerId)&&(identical(other.proto, proto) || other.proto == proto)&&(identical(other.reason, reason) || other.reason == reason)&&(identical(other.bytesTx, bytesTx) || other.bytesTx == bytesTx)&&(identical(other.bytesRx, bytesRx) || other.bytesRx == bytesRx));
}


@override
int get hashCode => Object.hash(runtimeType,peerId,proto,reason,bytesTx,bytesRx);

@override
String toString() {
  return 'NodeEventDto.sessionClosed(peerId: $peerId, proto: $proto, reason: $reason, bytesTx: $bytesTx, bytesRx: $bytesRx)';
}


}

/// @nodoc
abstract mixin class $NodeEventDto_SessionClosedCopyWith<$Res> implements $NodeEventDtoCopyWith<$Res> {
  factory $NodeEventDto_SessionClosedCopyWith(NodeEventDto_SessionClosed value, $Res Function(NodeEventDto_SessionClosed) _then) = _$NodeEventDto_SessionClosedCopyWithImpl;
@useResult
$Res call({
 String peerId, String proto, String reason, BigInt bytesTx, BigInt bytesRx
});




}
/// @nodoc
class _$NodeEventDto_SessionClosedCopyWithImpl<$Res>
    implements $NodeEventDto_SessionClosedCopyWith<$Res> {
  _$NodeEventDto_SessionClosedCopyWithImpl(this._self, this._then);

  final NodeEventDto_SessionClosed _self;
  final $Res Function(NodeEventDto_SessionClosed) _then;

/// Create a copy of NodeEventDto
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? peerId = null,Object? proto = null,Object? reason = null,Object? bytesTx = null,Object? bytesRx = null,}) {
  return _then(NodeEventDto_SessionClosed(
peerId: null == peerId ? _self.peerId : peerId // ignore: cast_nullable_to_non_nullable
as String,proto: null == proto ? _self.proto : proto // ignore: cast_nullable_to_non_nullable
as String,reason: null == reason ? _self.reason : reason // ignore: cast_nullable_to_non_nullable
as String,bytesTx: null == bytesTx ? _self.bytesTx : bytesTx // ignore: cast_nullable_to_non_nullable
as BigInt,bytesRx: null == bytesRx ? _self.bytesRx : bytesRx // ignore: cast_nullable_to_non_nullable
as BigInt,
  ));
}


}

/// @nodoc


class NodeEventDto_AddressChanged extends NodeEventDto {
  const NodeEventDto_AddressChanged({required  List<String> addrs}): _addrs = addrs,super._();
  

 final  List<String> _addrs;
 List<String> get addrs {
  if (_addrs is EqualUnmodifiableListView) return _addrs;
  // ignore: implicit_dynamic_type
  return EqualUnmodifiableListView(_addrs);
}


/// Create a copy of NodeEventDto
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$NodeEventDto_AddressChangedCopyWith<NodeEventDto_AddressChanged> get copyWith => _$NodeEventDto_AddressChangedCopyWithImpl<NodeEventDto_AddressChanged>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is NodeEventDto_AddressChanged&&const DeepCollectionEquality().equals(other._addrs, _addrs));
}


@override
int get hashCode => Object.hash(runtimeType,const DeepCollectionEquality().hash(_addrs));

@override
String toString() {
  return 'NodeEventDto.addressChanged(addrs: $addrs)';
}


}

/// @nodoc
abstract mixin class $NodeEventDto_AddressChangedCopyWith<$Res> implements $NodeEventDtoCopyWith<$Res> {
  factory $NodeEventDto_AddressChangedCopyWith(NodeEventDto_AddressChanged value, $Res Function(NodeEventDto_AddressChanged) _then) = _$NodeEventDto_AddressChangedCopyWithImpl;
@useResult
$Res call({
 List<String> addrs
});




}
/// @nodoc
class _$NodeEventDto_AddressChangedCopyWithImpl<$Res>
    implements $NodeEventDto_AddressChangedCopyWith<$Res> {
  _$NodeEventDto_AddressChangedCopyWithImpl(this._self, this._then);

  final NodeEventDto_AddressChanged _self;
  final $Res Function(NodeEventDto_AddressChanged) _then;

/// Create a copy of NodeEventDto
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? addrs = null,}) {
  return _then(NodeEventDto_AddressChanged(
addrs: null == addrs ? _self._addrs : addrs // ignore: cast_nullable_to_non_nullable
as List<String>,
  ));
}


}

/// @nodoc


class NodeEventDto_PeerVerified extends NodeEventDto {
  const NodeEventDto_PeerVerified({required this.peerId}): super._();
  

 final  String peerId;

/// Create a copy of NodeEventDto
/// with the given fields replaced by the non-null parameter values.
@JsonKey(includeFromJson: false, includeToJson: false)
@pragma('vm:prefer-inline')
$NodeEventDto_PeerVerifiedCopyWith<NodeEventDto_PeerVerified> get copyWith => _$NodeEventDto_PeerVerifiedCopyWithImpl<NodeEventDto_PeerVerified>(this, _$identity);



@override
bool operator ==(Object other) {
  return identical(this, other) || (other.runtimeType == runtimeType&&other is NodeEventDto_PeerVerified&&(identical(other.peerId, peerId) || other.peerId == peerId));
}


@override
int get hashCode => Object.hash(runtimeType,peerId);

@override
String toString() {
  return 'NodeEventDto.peerVerified(peerId: $peerId)';
}


}

/// @nodoc
abstract mixin class $NodeEventDto_PeerVerifiedCopyWith<$Res> implements $NodeEventDtoCopyWith<$Res> {
  factory $NodeEventDto_PeerVerifiedCopyWith(NodeEventDto_PeerVerified value, $Res Function(NodeEventDto_PeerVerified) _then) = _$NodeEventDto_PeerVerifiedCopyWithImpl;
@useResult
$Res call({
 String peerId
});




}
/// @nodoc
class _$NodeEventDto_PeerVerifiedCopyWithImpl<$Res>
    implements $NodeEventDto_PeerVerifiedCopyWith<$Res> {
  _$NodeEventDto_PeerVerifiedCopyWithImpl(this._self, this._then);

  final NodeEventDto_PeerVerified _self;
  final $Res Function(NodeEventDto_PeerVerified) _then;

/// Create a copy of NodeEventDto
/// with the given fields replaced by the non-null parameter values.
@pragma('vm:prefer-inline') $Res call({Object? peerId = null,}) {
  return _then(NodeEventDto_PeerVerified(
peerId: null == peerId ? _self.peerId : peerId // ignore: cast_nullable_to_non_nullable
as String,
  ));
}


}

// dart format on
